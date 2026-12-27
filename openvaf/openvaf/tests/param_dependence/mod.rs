//! Parameter dependence (Verilog-AMS 2023, 6.3.4).
//!
//! "A parameter (for example, gate_cap) can be defined with an expression containing
//! another parameter (for example, gate_width or gate_length). Since gate_cap depends on
//! the value of gate_width and gate_length, a modification of gate_width or gate_length
//! changes the value of gate_cap." "[...] an update of gate_width, whether by a defparam
//! statement or in an instantiation statement for the module which defined these
//! parameters, automatically updates gate_cap."
//!
//! OSDI has parameters of the model and parameters of the instance
//! (`(* type = "instance" *)`). A parameter of the model whose default value or range reads a
//! parameter of the instance, directly or through other parameters, or a hierarchical system
//! parameter (`$mfactor`, 6.3.6), has a value for each instance ([`follows`]). A value
//! outside of a range that reads a parameter of the instance is reported for the instance
//! ([`range`]). In the descriptor such a parameter is one of the model, as its declaration
//! says: the simulator sets it for the model.
//!
//! The simulator can ask for the value that an instance works with: for such a parameter
//! `access` with `ACCESS_FLAG_INSTANCE` returns the address of the value in the data of
//! the instance, in the representation that the model has it in, after the set-up of the
//! instance and to read only (the tests `access_*`). It returns NULL with `ACCESS_FLAG_SET`
//! besides, and for a parameter of the model that has one value for the model
//! ([`access_others`]). Without an instance (`inst` is NULL) there is no such value: NULL
//! for every parameter of the model ([`access_null_instance`]).

use std::ffi::{c_void, CStr};
use std::ptr;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, record_log, take_log, EvalFlags, OsdiDescriptor, OsdiInitInfo, OsdiInstance,
    OsdiModel, OsdiSimParas, ACCESS_FLAG_INSTANCE, ACCESS_FLAG_READ, ACCESS_FLAG_SET,
    EVAL_RET_FLAG_FATAL, EVAL_RET_FLAG_FINISH, EVAL_RET_FLAG_STOP, INIT_HIDDEN_STATE,
    LOG_LVL_DISPLAY, LOG_LVL_ERR, LOG_LVL_FATAL, LOG_LVL_INFO, LOG_LVL_WARN, PARA_KIND_INST,
    PARA_KIND_MASK, PARA_KIND_MODEL,
};
use crate::mock_sim::MockSimulation;

const SRC: &str = r#"`include "disciplines.vams"
module pd(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real w = 1.0;
    (* type = "instance" *) parameter real l = 2.0 from (0:inf);
    parameter real g = 1m;
    // reads parameters of the instance
    parameter real area = w * l;
    // through another parameter
    parameter real cap = 3 * area;
    // of the model: reads none of the instance
    parameter real kept = 5 * g;
    // through a local parameter, which has the value of its expression for each instance
    localparam real half = w / 2;
    parameter real quarter = half / 2;
    // a local parameter of the model's parameters only, and one that reads it
    localparam real twice = 2 * g;
    parameter real last = 10 * twice;
    // a hierarchical system parameter
    parameter real mult = 2 * $mfactor;
    // an array with one element that reads a parameter of the instance
    parameter real c[0:1] = '{7.0, w};
    // whether a parameter of the instance is given
    parameter real seen = $param_given(w) ? 1.0 : 2.0;
    // the attribute says what the declaration without it says: one of the model
    (* type = "model" *) parameter real fixed = 2 * w;
    (* desc = "area" *) real o_area;
    (* desc = "cap" *) real o_cap;
    (* desc = "kept" *) real o_kept;
    (* desc = "quarter" *) real o_quarter;
    (* desc = "last" *) real o_last;
    (* desc = "mult" *) real o_mult;
    (* desc = "c[0]" *) real o_c0;
    (* desc = "c[1]" *) real o_c1;
    (* desc = "seen" *) real o_seen;
    (* desc = "fixed" *) real o_fixed;
    (* desc = "whether area is given" *) real o_given;
    analog begin
        o_area = area;
        o_cap = cap;
        o_kept = kept;
        o_quarter = quarter;
        o_last = last;
        o_mult = mult;
        o_c0 = c[0];
        o_c1 = c[1];
        o_seen = seen;
        o_fixed = fixed;
        o_given = $param_given(area) ? 1.0 : 0.0;
        I(a, b) <+ g * V(a, b);
    end
endmodule

module pd_range(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real w = 1.0;
    parameter real lim = 0.5 from [0:w);
    analog I(a, b) <+ lim * V(a, b);
endmodule
"#;

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

/// The parameters as a netlist gives them: on the model line and on the instance line
#[derive(Default, Clone, Copy)]
struct Given {
    model: &'static [(&'static str, f64)],
    instance: &'static [(&'static str, f64)],
}

const OUTPUTS: [&str; 11] = [
    "o_area",
    "o_cap",
    "o_kept",
    "o_quarter",
    "o_last",
    "o_mult",
    "o_c0",
    "o_c1",
    "o_seen",
    "o_fixed",
    "o_given",
];

impl Given {
    /// The value of a parameter as the standard gives it for this instance
    fn value(&self, name: &str) -> f64 {
        // an output variable has the value of its parameter
        let name = name.strip_prefix("o_").unwrap_or(name);
        if name == "given" {
            // a parameter of the model is given on the model line
            return if self.model.iter().any(|it| it.0 == "area") { 1.0 } else { 0.0 };
        }
        let given = |name: &str| {
            let find = |set: &[(&str, f64)]| set.iter().find(|it| it.0 == name).map(|it| it.1);
            find(self.instance).or_else(|| find(self.model))
        };
        if let Some(val) = given(name) {
            return val;
        }
        match name {
            "w" => 1.0,
            "l" => 2.0,
            "g" => 1e-3,
            "$mfactor" => 1.0,
            "area" => self.value("w") * self.value("l"),
            "cap" => 3.0 * self.value("area"),
            "kept" => 5.0 * self.value("g"),
            "quarter" => self.value("w") / 4.0,
            "last" => 20.0 * self.value("g"),
            "mult" => 2.0 * self.value("$mfactor"),
            "c0" => 7.0,
            "c1" => self.value("w"),
            // given for the instance: on its line or on the line of its model
            "seen" if given("w").is_some() => 1.0,
            "seen" => 2.0,
            "fixed" => 2.0 * self.value("w"),
            _ => unreachable!("{name}"),
        }
    }

    /// The parameters as the instance of `pd` has them, by its output variables
    fn outputs(&self, desc: &'static OsdiDescriptor) -> Result<Vec<f64>> {
        let model = desc.new_model();
        for &(name, val) in self.model {
            model.set_real_param(desc.param_id(name), val);
        }
        model.process_params()?;
        let mut instance = model.new_instance();
        for &(name, val) in self.instance {
            instance.set_real_param(desc.param_id(name), val);
        }
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
        Ok(OUTPUTS.iter().map(|name| instance.real_opvar(&model, desc.opvar_id(name))).collect())
    }
}

pub fn follows() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let sets = [
        Given::default(),
        Given { instance: &[("w", 3.0)], ..Default::default() },
        Given { model: &[("w", 4.0)], ..Default::default() },
        Given { model: &[("w", 4.0)], instance: &[("w", 3.0)] },
        Given { model: &[("l", 0.5)], instance: &[("w", 3.0), ("l", 5.0)] },
        Given { instance: &[("w", -2.5), ("l", 1e-6)], ..Default::default() },
        Given { instance: &[("w", 1e9)], ..Default::default() },
        // a parameter that follows the instance and is given: the value that is given
        Given { model: &[("area", 100.0)], instance: &[("w", 3.0)] },
        Given { model: &[("cap", 7.0)], instance: &[("w", 3.0)] },
        Given { model: &[("quarter", 9.0)], instance: &[("w", 3.0)] },
        Given { model: &[("area", 100.0), ("w", 4.0)], instance: &[("l", 50.0)] },
        // the parameters of the model
        Given { model: &[("g", 0.25)], instance: &[("w", 3.0)] },
        Given { model: &[("kept", 8.0), ("last", 9.0)], instance: &[("w", 3.0)] },
        // a hierarchical system parameter
        Given { instance: &[("$mfactor", 3.0)], ..Default::default() },
        Given { model: &[("mult", 0.5)], instance: &[("$mfactor", 3.0)] },
        // $param_given of a parameter of the instance
        Given { model: &[("seen", 5.0)], instance: &[("w", 3.0)] },
        Given { model: &[("w", 4.0), ("seen", 6.0)], ..Default::default() },
        // with the attribute
        Given { model: &[("fixed", 9.0)], instance: &[("w", 3.0)] },
        Given { model: &[("w", 4.0)], instance: &[("l", 3.0)] },
    ];

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_param_dependence_follows_{compact}.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "pd");

        // the descriptor has the parameters as they are declared: those of the instance
        // first, then those of the model in the order of their declarations
        let params = desc.params();
        let declared: Vec<_> = params
            .iter()
            .map(|param| (unsafe { osdi_str(*param.name) }, param.flags & PARA_KIND_MASK))
            .collect();
        let expected = [
            ("$mfactor", PARA_KIND_INST),
            ("w", PARA_KIND_INST),
            ("l", PARA_KIND_INST),
            ("g", PARA_KIND_MODEL),
            ("area", PARA_KIND_MODEL),
            ("cap", PARA_KIND_MODEL),
            ("kept", PARA_KIND_MODEL),
            ("quarter", PARA_KIND_MODEL),
            ("last", PARA_KIND_MODEL),
            ("mult", PARA_KIND_MODEL),
            ("c", PARA_KIND_MODEL),
            ("seen", PARA_KIND_MODEL),
            ("fixed", PARA_KIND_MODEL),
        ];
        assert_eq!(declared, expected, "compact={compact}: the parameters of pd");
        for (n, set) in sets.iter().enumerate() {
            let outputs = set.outputs(desc)?;
            for (name, val) in OUTPUTS.iter().zip(outputs) {
                let exp = set.value(name);
                assert!(
                    (val - exp).abs() <= 1e-12 * exp.abs(),
                    "compact={compact} set {n}: {name} is {val:e}, expected {exp:e}"
                );
            }
        }

        // the array as a whole, on the model line
        let model = desc.new_model();
        model.set_real_array_param(desc.param_id("c"), &[1.0, 11.0]);
        model.process_params()?;
        let mut instance = model.new_instance();
        instance.set_real_param(desc.param_id("w"), 3.0);
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
        let c = ["o_c0", "o_c1"].map(|name| instance.real_opvar(&model, desc.opvar_id(name)));
        assert_eq!(c, [1.0, 11.0], "compact={compact}: c given");

        // two instances of one model, each with its own w
        let model = desc.new_model();
        model.set_real_param(desc.param_id("l"), 10.0);
        model.process_params()?;
        for w in [2.0, 7.0, 0.125] {
            let mut instance = model.new_instance();
            instance.set_real_param(desc.param_id("w"), w);
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 1.0);
            sim.set_voltage("b", 0.0);
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
            let area = instance.real_opvar(&model, desc.opvar_id("o_area"));
            assert_eq!(area, 10.0 * w, "compact={compact}: area of the instance with w={w}");
        }
    }
    Ok(())
}

pub fn range() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_param_dependence_range_{compact}.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "pd_range");
        let lim = &desc.params()[desc.param_id("lim") as usize];
        assert_eq!(lim.flags & PARA_KIND_MASK, PARA_KIND_MODEL, "compact={compact}");

        // the current at 1 V, or the error; w is that of the instance line
        let current_of = |model_w: Option<f64>, w: Option<f64>, lim: Option<f64>| -> Result<f64> {
            let model = desc.new_model();
            if let Some(w) = model_w {
                model.set_real_param(desc.param_id("w"), w);
            }
            if let Some(lim) = lim {
                model.set_real_param(desc.param_id("lim"), lim);
            }
            model.process_params()?;
            let mut instance = model.new_instance();
            if let Some(w) = w {
                instance.set_real_param(desc.param_id("w"), w);
            }
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 1.0);
            sim.set_voltage("b", 0.0);
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            Ok(sim.read_residual("a").0)
        };
        let current = |w, lim| current_of(None, w, lim);
        // lim = 0.5 is inside of [0:w) for w = 1 and for w = 3
        assert_eq!(current(None, None)?, 0.5, "compact={compact}");
        assert_eq!(current(Some(3.0), None)?, 0.5, "compact={compact}");
        assert_eq!(current(Some(3.0), Some(2.5))?, 2.5, "compact={compact}");
        // and outside of it for w = 0.25, which only the instance knows
        for (w, lim) in [(Some(0.25), None), (Some(3.0), Some(3.0)), (None, Some(2.5))] {
            let err = current(w, lim).expect_err("lim is outside of [0:w)");
            let msg = format!("{err:?}");
            assert!(
                msg.contains("value supplied for parameter 'lim' is out of bounds"),
                "compact={compact} w={w:?} lim={lim:?}: {msg}"
            );
        }
        // the range is that of the instance: w of the model line does not count where the
        // instance has its own
        assert_eq!(current_of(Some(0.25), Some(3.0), None)?, 0.5, "compact={compact}");
        assert_eq!(current_of(Some(0.25), Some(3.0), Some(2.5))?, 2.5, "compact={compact}");
        assert_eq!(current_of(Some(3.0), None, Some(2.5))?, 2.5, "compact={compact}");
        for (model_w, w, lim) in
            [(0.25, None, None), (3.0, Some(0.25), None), (3.0, Some(1.0), Some(2.5))]
        {
            let err = current_of(Some(model_w), w, lim).expect_err("lim is outside of [0:w)");
            let msg = format!("{err:?}");
            assert!(
                msg.contains("value supplied for parameter 'lim' is out of bounds"),
                "compact={compact} model w={model_w} w={w:?} lim={lim:?}: {msg}"
            );
        }
    }
    Ok(())
}

/// The modules of the tests of `access`: `pa` has parameters of the model of every type
/// that follow the instance, and three that do not (`g`, `j`, `label`); in `pa_range` only
/// the ranges read a parameter of the instance.
const ACCESS_SRC: &str = r#"`include "disciplines.vams"
module pa(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real w = 1.0;
    (* type = "instance" *) parameter integer k = 3;
    (* type = "instance" *) parameter string s = "one";
    // of the model alone: one value for the model
    parameter real g = 1m;
    parameter integer j = 7;
    parameter string label = "plain";
    // the default value reads a parameter of the instance
    parameter real p = 2 * w;
    // through another parameter
    parameter real cap = 3 * p;
    // an integer
    parameter integer n = 2 * k;
    // a hierarchical system parameter
    parameter real mult = 2 * $mfactor;
    // arrays: each follows as a whole
    parameter real c[0:2] = '{7.0, w, -w};
    parameter integer m[0:1] = '{k, -4};
    parameter string names[0:1] = '{"first", s};
    // strings
    parameter string t = s;
    parameter string u = (w > 2.0) ? "big" : "small";
    (* desc = "p" *) real o_p;
    (* desc = "cap" *) real o_cap;
    (* desc = "n" *) integer o_n;
    (* desc = "mult" *) real o_mult;
    (* desc = "c[0]" *) real o_c0;
    (* desc = "c[1]" *) real o_c1;
    (* desc = "c[2]" *) real o_c2;
    (* desc = "m[0]" *) integer o_m0;
    (* desc = "m[1]" *) integer o_m1;
    (* desc = "names[0]" *) string o_names0;
    (* desc = "names[1]" *) string o_names1;
    (* desc = "t" *) string o_t;
    (* desc = "u" *) string o_u;
    (* desc = "label" *) string o_label;
    analog begin
        o_p = p;
        o_cap = cap;
        o_n = n;
        o_mult = mult;
        o_c0 = c[0];
        o_c1 = c[1];
        o_c2 = c[2];
        o_m0 = m[0];
        o_m1 = m[1];
        o_names0 = names[0];
        o_names1 = names[1];
        o_t = t;
        o_u = u;
        o_label = label;
        I(a, b) <+ g * j * V(a, b);
    end
endmodule

module pa_range(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real w = 1.0;
    (* type = "instance" *) parameter integer k = 3;
    // only the range reads a parameter of the instance
    parameter real lim = 5.0 from (0:10*w);
    parameter integer top = 4 from [0:2*k];
    (* desc = "lim" *) real o_lim;
    (* desc = "top" *) integer o_top;
    analog begin
        o_lim = lim;
        o_top = top;
        I(a, b) <+ lim * V(a, b);
    end
endmodule
"#;

/// The value of a parameter on the line of a model or of an instance
#[derive(Clone, Copy)]
enum Val {
    Real(f64),
    Int(i32),
    Str(&'static CStr),
}
use Val::{Int, Real, Str};

/// The module `name` of [`ACCESS_SRC`], compiled for the test `test`. A file of its own
/// for each test and each pass: a library loaded from the same path again is the one
/// already loaded.
fn access_module(test: &str, name: &str, compact: bool) -> Result<&'static OsdiDescriptor> {
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_param_dependence_access_{test}_{compact}.va"));
    std::fs::write(&root_file, ACCESS_SRC)?;
    Ok(module(compile_and_load_modules(&root_file, compact), name))
}

/// A model of `desc` with `given` on its line, set up
fn model_with(desc: &'static OsdiDescriptor, given: &[(&str, Val)]) -> Result<OsdiModel> {
    let model = desc.new_model();
    for &(name, val) in given {
        let id = desc.param_id(name);
        match val {
            Real(val) => model.set_real_param(id, val),
            Int(val) => model.set_int_param(id, val),
            Str(val) => model.set_str_param(id, val),
        }
    }
    model.process_params()?;
    Ok(model)
}

const OP: EvalFlags = EvalFlags::ANALYSIS_DC.union(EvalFlags::CALC_OP);

/// An instance of `model` with `given` on its line, set up and evaluated once
fn instance_with(
    model: &OsdiModel,
    given: &[(&str, Val)],
) -> Result<(OsdiInstance, MockSimulation)> {
    let desc = model.descriptor;
    let mut instance = model.new_instance();
    for &(name, val) in given {
        let id = desc.param_id(name);
        match val {
            Real(val) => instance.set_real_param(id, val),
            Int(val) => instance.set_int_param(id, val),
            Str(val) => instance.set_str_param(id, val),
        }
    }
    let mut sim = instance.mock_simulation(model, desc.num_terminals, 300.0)?;
    sim.set_voltage("a", 1.0);
    sim.set_voltage("b", 0.0);
    instance.eval(model, &mut sim, OP);
    Ok((instance, sim))
}

/// The real parameter `param` of the model has the value `expected` for `instance`:
/// `access` gives for the instance the value that its evaluation read (the output
/// variable `o_<param>`).
#[track_caller]
fn assert_real(what: &str, instance: &OsdiInstance, model: &OsdiModel, param: &str, expected: f64) {
    let desc = model.descriptor;
    let val = instance.real_param(model, desc.param_id(param));
    let read = instance.real_opvar(model, desc.opvar_id(&format!("o_{param}")));
    assert_eq!(val, Some(read), "{what}: {param} of the instance, and what its evaluation read");
    assert!(
        (read - expected).abs() <= 1e-12 * expected.abs(),
        "{what}: {param} is {read:e}, expected {expected:e}"
    );
}

/// As [`assert_real`], for an integer
#[track_caller]
fn assert_int(what: &str, instance: &OsdiInstance, model: &OsdiModel, param: &str, expected: i32) {
    let desc = model.descriptor;
    let val = instance.int_param(model, desc.param_id(param));
    let read = instance.int_opvar(model, desc.opvar_id(&format!("o_{param}")));
    assert_eq!(val, Some(read), "{what}: {param} of the instance, and what its evaluation read");
    assert_eq!(read, expected, "{what}: {param}");
}

/// As [`assert_real`], for a string
#[track_caller]
fn assert_str(what: &str, instance: &OsdiInstance, model: &OsdiModel, param: &str, expected: &str) {
    let desc = model.descriptor;
    let val = instance.str_param(model, desc.param_id(param));
    let read = instance.str_opvar(model, desc.opvar_id(&format!("o_{param}")));
    assert_eq!(val, Some(read), "{what}: {param} of the instance, and what its evaluation read");
    assert_eq!(read, expected, "{what}: {param}");
}

/// The address that `access` returns for the parameter `id` and the instance
fn address(instance: &OsdiInstance, model: &OsdiModel, id: u32) -> usize {
    instance.descriptor.access(instance.data, model.data, id, ACCESS_FLAG_INSTANCE) as usize
}

/// A real parameter whose default value reads a parameter of the instance: two instances
/// of one model, each with its own value; an instance that is altered; values over
/// several decades and of both signs.
pub fn access_real() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let desc = access_module("real", "pa", compact)?;
        let (w, p, cap) = (desc.param_id("w"), desc.param_id("p"), desc.param_id("cap"));

        // w on the line of each instance: p = 2 * w, cap = 3 * p
        let what = format!("compact={compact}, w on the instances");
        let model = model_with(desc, &[])?;
        let (first, mut sim) = instance_with(&model, &[("w", Real(4.0))])?;
        let (second, _sim) = instance_with(&model, &[("w", Real(3.0))])?;
        assert_real(&what, &first, &model, "p", 8.0);
        assert_real(&what, &first, &model, "cap", 24.0);
        assert_real(&what, &second, &model, "p", 6.0);
        assert_real(&what, &second, &model, "cap", 18.0);
        // each instance has its own, and the model has what its own w gives
        assert_ne!(address(&first, &model, p), address(&second, &model, p), "{what}");
        assert_eq!(model.real_param(p), 2.0, "{what}: p of the model");
        assert_eq!(model.real_param(cap), 6.0, "{what}: cap of the model");
        assert!(!model.param_given(p) && !model.param_given(cap), "{what}");

        // w of the first instance is altered: after its next set-up the value is the new one
        first.set_real_param(w, 0.5);
        first.setup_again(&model, desc.num_terminals, 300.0, true)?;
        assert_eq!(first.real_param(&model, p), Some(1.0), "{what}: p after w=0.5");
        assert_eq!(first.real_param(&model, cap), Some(3.0), "{what}: cap after w=0.5");
        first.eval(&model, &mut sim, OP);
        assert_real(&what, &first, &model, "p", 1.0);
        assert_real(&what, &first, &model, "cap", 3.0);
        // and the other instance has what it had
        assert_real(&what, &second, &model, "p", 6.0);
        assert_real(&what, &second, &model, "cap", 18.0);

        // w on the model line: an instance without w has that one
        let what = format!("compact={compact}, w on the model");
        let model = model_with(desc, &[("w", Real(4.0))])?;
        let (first, _sim) = instance_with(&model, &[])?;
        let (second, _sim) = instance_with(&model, &[("w", Real(3.0))])?;
        assert_real(&what, &first, &model, "p", 8.0);
        assert_real(&what, &first, &model, "cap", 24.0);
        assert_real(&what, &second, &model, "p", 6.0);
        assert_real(&what, &second, &model, "cap", 18.0);
        assert_eq!(model.real_param(p), 8.0, "{what}: p of the model");

        // several decades, both signs
        let model = model_with(desc, &[])?;
        for (w, p, cap) in [
            (1e-9, 2e-9, 6e-9),
            (-2.5, -5.0, -15.0),
            (1e9, 2e9, 6e9),
            (-3e-30, -6e-30, -1.8e-29),
            (4e15, 8e15, 2.4e16),
        ] {
            let what = format!("compact={compact}, w={w:e}");
            let (instance, _sim) = instance_with(&model, &[("w", Real(w))])?;
            assert_real(&what, &instance, &model, "p", p);
            assert_real(&what, &instance, &model, "cap", cap);
        }
    }
    Ok(())
}

/// Such a parameter given on the model line: every instance works with that value, and
/// that is what `access` gives for each of them.
pub fn access_given() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let desc = access_module("given", "pa", compact)?;
        let (p, cap) = (desc.param_id("p"), desc.param_id("cap"));

        for given in [5.0, -3e8, 1e-12] {
            let what = format!("compact={compact}, p={given:e} on the model");
            let model = model_with(desc, &[("p", Real(given))])?;
            let (first, _sim) = instance_with(&model, &[("w", Real(4.0))])?;
            let (second, _sim) = instance_with(&model, &[("w", Real(3.0))])?;
            for instance in [&first, &second] {
                assert_real(&what, instance, &model, "p", given);
                // cap is not given: 3 * p
                assert_real(&what, instance, &model, "cap", 3.0 * given);
            }
            // each instance has a value of its own, the model has the given one
            assert_ne!(address(&first, &model, p), address(&second, &model, p), "{what}");
            assert_eq!(model.real_param(p), given, "{what}: p of the model");
            assert!(model.param_given(p) && !model.param_given(cap), "{what}");
        }

        // the parameter that reads it is given, p is not
        let what = format!("compact={compact}, cap=7 on the model");
        let model = model_with(desc, &[("cap", Real(7.0))])?;
        let (instance, _sim) = instance_with(&model, &[("w", Real(4.0))])?;
        assert_real(&what, &instance, &model, "p", 8.0);
        assert_real(&what, &instance, &model, "cap", 7.0);

        // given after the instance was set up (the model is altered): the next set-up of
        // the instance has it
        let what = format!("compact={compact}, p=-7.5 on the model later on");
        let model = model_with(desc, &[])?;
        let (instance, mut sim) = instance_with(&model, &[("w", Real(4.0))])?;
        assert_real(&what, &instance, &model, "p", 8.0);
        model.set_real_param(p, -7.5);
        model.process_params()?;
        instance.setup_again(&model, desc.num_terminals, 300.0, true)?;
        instance.eval(&model, &mut sim, OP);
        assert_real(&what, &instance, &model, "p", -7.5);
        assert_real(&what, &instance, &model, "cap", -22.5);
    }
    Ok(())
}

/// A parameter that follows the instance by its range alone
pub fn access_range() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let desc = access_module("range", "pa_range", compact)?;
        let (lim, top) = (desc.param_id("lim"), desc.param_id("top"));

        // lim = 5.0 from (0:10*w) and top = 4 from [0:2*k]: the default values
        let what = format!("compact={compact}");
        let model = model_with(desc, &[])?;
        let (first, _sim) = instance_with(&model, &[("w", Real(4.0)), ("k", Int(5))])?;
        let (second, _sim) = instance_with(&model, &[("w", Real(3.0))])?;
        for instance in [&first, &second] {
            assert_real(&what, instance, &model, "lim", 5.0);
            assert_int(&what, instance, &model, "top", 4);
        }
        assert_ne!(address(&first, &model, lim), address(&second, &model, lim), "{what}");
        assert_ne!(address(&first, &model, top), address(&second, &model, top), "{what}");
        assert_eq!(model.real_param(lim), 5.0, "{what}: lim of the model");
        assert_eq!(model.int_param(top), 4, "{what}: top of the model");

        // given on the model line, inside of the range of each instance
        let what = format!("compact={compact}, lim=20 top=6 on the model");
        let model = model_with(desc, &[("lim", Real(20.0)), ("top", Int(6))])?;
        let (first, _sim) = instance_with(&model, &[("w", Real(4.0)), ("k", Int(5))])?;
        let (second, _sim) = instance_with(&model, &[("w", Real(3.0))])?;
        for instance in [&first, &second] {
            assert_real(&what, instance, &model, "lim", 20.0);
            assert_int(&what, instance, &model, "top", 6);
        }

        // a wide and a narrow range
        for (w, lim) in [(1e9, 3e9), (1e-6, 2.5e-6)] {
            let what = format!("compact={compact}, w={w:e} lim={lim:e}");
            let model = model_with(desc, &[("lim", Real(lim))])?;
            let (instance, _sim) = instance_with(&model, &[("w", Real(w))])?;
            assert_real(&what, &instance, &model, "lim", lim);
        }
    }
    Ok(())
}

/// An integer parameter that follows the instance: `access` returns the address of an
/// `int32_t`, as it does for the value of the model.
pub fn access_integer() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let desc = access_module("integer", "pa", compact)?;
        let (k, n) = (desc.param_id("k"), desc.param_id("n"));

        // n = 2 * k
        let model = model_with(desc, &[])?;
        for (k, n) in [(5, 10), (-7, -14), (1_000_000, 2_000_000), (-1_000_000_000, -2_000_000_000)]
        {
            let what = format!("compact={compact}, k={k}");
            let (instance, _sim) = instance_with(&model, &[("k", Int(k))])?;
            assert_int(&what, &instance, &model, "n", n);
        }
        // k is not given: its default value, 3
        let what = format!("compact={compact}");
        let (first, mut sim) = instance_with(&model, &[])?;
        let (second, _sim) = instance_with(&model, &[("k", Int(-1))])?;
        assert_int(&what, &first, &model, "n", 6);
        assert_int(&what, &second, &model, "n", -2);
        assert_ne!(address(&first, &model, n), address(&second, &model, n), "{what}");
        assert_eq!(model.int_param(n), 6, "{what}: n of the model");

        // k of the first instance is altered
        first.set_int_param(k, 9);
        first.setup_again(&model, desc.num_terminals, 300.0, true)?;
        assert_eq!(first.int_param(&model, n), Some(18), "{what}: n after k=9");
        first.eval(&model, &mut sim, OP);
        assert_int(&what, &first, &model, "n", 18);
        assert_int(&what, &second, &model, "n", -2);

        // k on the model line, and n on the model line
        let what = format!("compact={compact}, k=20 on the model");
        let model = model_with(desc, &[("k", Int(20))])?;
        let (instance, _sim) = instance_with(&model, &[])?;
        assert_int(&what, &instance, &model, "n", 40);
        let what = format!("compact={compact}, n=42 on the model");
        let model = model_with(desc, &[("n", Int(42))])?;
        for k in [5, -7] {
            let (instance, _sim) = instance_with(&model, &[("k", Int(k))])?;
            assert_int(&what, &instance, &model, "n", 42);
        }
        assert_eq!(model.int_param(n), 42, "{what}: n of the model");
    }
    Ok(())
}

/// An array parameter that follows the instance: `access` returns the address of its
/// first element in the data of the instance, behind which the others follow, as it does
/// for the values of the model.
pub fn access_arrays() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let desc = access_module("arrays", "pa", compact)?;
        let (c, m, names) = (desc.param_id("c"), desc.param_id("m"), desc.param_id("names"));
        // what the evaluation of an instance read
        let read = |instance: &OsdiInstance, model: &OsdiModel| {
            let real = |name| instance.real_opvar(model, desc.opvar_id(name));
            let int = |name| instance.int_opvar(model, desc.opvar_id(name));
            let str = |name| instance.str_opvar(model, desc.opvar_id(name));
            (
                Some(vec![real("o_c0"), real("o_c1"), real("o_c2")]),
                Some(vec![int("o_m0"), int("o_m1")]),
                Some(vec![str("o_names0"), str("o_names1")]),
            )
        };

        // c[0:2] = '{7.0, w, -w}, m[0:1] = '{k, -4}, names[0:1] = '{"first", s}
        let what = format!("compact={compact}");
        let model = model_with(desc, &[])?;
        let (first, _sim) =
            instance_with(&model, &[("w", Real(4.0)), ("k", Int(5)), ("s", Str(c"two"))])?;
        let (second, _sim) = instance_with(&model, &[("w", Real(-3e-7))])?;
        assert_eq!(first.real_array_param(&model, c), Some(vec![7.0, 4.0, -4.0]), "{what}");
        assert_eq!(first.int_array_param(&model, m), Some(vec![5, -4]), "{what}");
        assert_eq!(first.str_array_param(&model, names), Some(vec!["first", "two"]), "{what}");
        assert_eq!(second.real_array_param(&model, c), Some(vec![7.0, -3e-7, 3e-7]), "{what}");
        assert_eq!(second.int_array_param(&model, m), Some(vec![3, -4]), "{what}");
        assert_eq!(second.str_array_param(&model, names), Some(vec!["first", "one"]), "{what}");
        for instance in [&first, &second] {
            let vals = (
                instance.real_array_param(&model, c),
                instance.int_array_param(&model, m),
                instance.str_array_param(&model, names),
            );
            assert_eq!(vals, read(instance, &model), "{what}: what the evaluation read");
        }
        assert_ne!(address(&first, &model, c), address(&second, &model, c), "{what}");
        assert_eq!(model.real_array_param(c), [7.0, 1.0, -1.0], "{what}: c of the model");

        // given as a whole on the model line
        let what = format!("compact={compact}, c and m on the model");
        let model = desc.new_model();
        model.set_real_array_param(c, &[1.0, 11.0, -13.0]);
        model.set_int_array_param(m, &[8, 9]);
        model.process_params()?;
        let (first, _sim) = instance_with(&model, &[("w", Real(4.0)), ("k", Int(5))])?;
        let (second, _sim) = instance_with(&model, &[])?;
        for instance in [&first, &second] {
            let vals = (instance.real_array_param(&model, c), instance.int_array_param(&model, m));
            assert_eq!(vals, (Some(vec![1.0, 11.0, -13.0]), Some(vec![8, 9])), "{what}");
            let (c, m, _) = read(instance, &model);
            assert_eq!(vals, (c, m), "{what}: what the evaluation read");
        }
    }
    Ok(())
}

/// A string parameter that follows the instance: `access` returns the address of a
/// `char *` in the data of the instance, as it does for the value of the model.
pub fn access_strings() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let desc = access_module("strings", "pa", compact)?;
        let (t, u) = (desc.param_id("t"), desc.param_id("u"));

        // t = s, u = (w > 2.0) ? "big" : "small"
        let what = format!("compact={compact}");
        let model = model_with(desc, &[])?;
        let (first, _sim) = instance_with(&model, &[("w", Real(4.0)), ("s", Str(c"two"))])?;
        let (second, _sim) = instance_with(&model, &[])?;
        assert_str(&what, &first, &model, "t", "two");
        assert_str(&what, &first, &model, "u", "big");
        assert_str(&what, &second, &model, "t", "one");
        assert_str(&what, &second, &model, "u", "small");
        assert_ne!(address(&first, &model, t), address(&second, &model, t), "{what}");
        assert_eq!(model.str_param(t), "one", "{what}: t of the model");
        assert_eq!(model.str_param(u), "small", "{what}: u of the model");

        // t on the model line
        let what = format!("compact={compact}, t on the model");
        let model = model_with(desc, &[("t", Str(c"mine"))])?;
        let (first, _sim) = instance_with(&model, &[("w", Real(4.0)), ("s", Str(c"two"))])?;
        let (second, _sim) = instance_with(&model, &[])?;
        for instance in [&first, &second] {
            assert_str(&what, instance, &model, "t", "mine");
        }
        assert_str(&what, &first, &model, "u", "big");
        assert_eq!(model.str_param(t), "mine", "{what}: t of the model");
    }
    Ok(())
}

/// A parameter that reads a hierarchical system parameter
pub fn access_mfactor() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let desc = access_module("mfactor", "pa", compact)?;
        let mult = desc.param_id("mult");

        // mult = 2 * $mfactor
        let model = model_with(desc, &[])?;
        for (mfactor, mult) in [(3.0, 6.0), (0.5, 1.0), (1e6, 2e6), (1e-9, 2e-9)] {
            let what = format!("compact={compact}, $mfactor={mfactor:e}");
            let (instance, _sim) = instance_with(&model, &[("$mfactor", Real(mfactor))])?;
            assert_real(&what, &instance, &model, "mult", mult);
        }
        // $mfactor is not given: 1
        let what = format!("compact={compact}");
        let (instance, _sim) = instance_with(&model, &[])?;
        assert_real(&what, &instance, &model, "mult", 2.0);
        assert_eq!(model.real_param(mult), 2.0, "{what}: mult of the model");

        // mult on the model line
        let what = format!("compact={compact}, mult=0.5 on the model");
        let model = model_with(desc, &[("mult", Real(0.5))])?;
        let (instance, _sim) = instance_with(&model, &[("$mfactor", Real(3.0))])?;
        assert_real(&what, &instance, &model, "mult", 0.5);
    }
    Ok(())
}

/// What `access` did before and does as before: NULL for a parameter of the model that
/// has one value for the model; the value of a parameter of the instance; nothing is set
/// for the instance that is a parameter of the model (`ACCESS_FLAG_SET |
/// ACCESS_FLAG_INSTANCE`: NULL, also for one that follows the instance); without
/// `ACCESS_FLAG_INSTANCE` the value of the model, which `ACCESS_FLAG_SET` gives.
pub fn access_others() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let desc = access_module("others", "pa", compact)?;
        let id = |name| desc.param_id(name);
        let what = format!("compact={compact}");
        let model = model_with(desc, &[])?;
        let (first, _sim) =
            instance_with(&model, &[("w", Real(4.0)), ("k", Int(5)), ("s", Str(c"two"))])?;
        let (second, _sim) = instance_with(&model, &[])?;

        // a parameter of the model that reads none of the instance: the model has it
        for instance in [&first, &second] {
            assert_eq!(instance.real_param(&model, id("g")), None, "{what}: g");
            assert_eq!(instance.int_param(&model, id("j")), None, "{what}: j");
            assert_eq!(instance.str_param(&model, id("label")), None, "{what}: label");
        }
        assert_eq!(model.real_param(id("g")), 1e-3, "{what}: g of the model");
        assert_eq!(model.int_param(id("j")), 7, "{what}: j of the model");
        assert_eq!(model.str_param(id("label")), "plain", "{what}: label of the model");

        // a parameter of the instance: the value of its line, or its default value
        assert_eq!(first.real_param(&model, id("w")), Some(4.0), "{what}: w");
        assert_eq!(first.int_param(&model, id("k")), Some(5), "{what}: k");
        assert_eq!(first.str_param(&model, id("s")), Some("two"), "{what}: s");
        assert_eq!(second.real_param(&model, id("w")), Some(1.0), "{what}: w");
        assert_eq!(second.int_param(&model, id("k")), Some(3), "{what}: k");
        assert_eq!(second.str_param(&model, id("s")), Some("one"), "{what}: s");
        assert_eq!(second.real_param(&model, id("$mfactor")), Some(1.0), "{what}: $mfactor");
        // and what the model has for it
        assert_eq!(model.real_param(id("w")), 1.0, "{what}: w of the model");
        assert_eq!(model.int_param(id("k")), 3, "{what}: k of the model");

        // an id that the descriptor does not have
        let unknown = desc.num_params + desc.num_opvars;
        for flags in [ACCESS_FLAG_READ, ACCESS_FLAG_SET] {
            for flags in [flags, flags | ACCESS_FLAG_INSTANCE] {
                let ptr = desc.access(first.data, model.data, unknown, flags);
                assert!(ptr.is_null(), "{what}: id {unknown} with the flags {flags}");
            }
        }

        // a parameter of the model is not set for an instance, one that follows the
        // instance neither: NULL, and nothing is given
        let of_model = ["g", "j", "label", "p", "cap", "n", "mult", "c", "m", "names", "t", "u"];
        for name in of_model {
            let flags = ACCESS_FLAG_SET | ACCESS_FLAG_INSTANCE;
            let ptr = desc.access(first.data, model.data, id(name), flags);
            assert!(ptr.is_null(), "{what}: {name} set for the instance");
            assert!(!model.param_given(id(name)), "{what}: {name} is given for the model");
            assert!(!first.param_given(id(name)), "{what}: {name} is given for the instance");
        }
        // a parameter of the instance is: the address is that of its value, and it is given
        let read = address(&second, &model, id("w"));
        assert!(!second.param_given(id("w")), "{what}: w is given");
        let flags = ACCESS_FLAG_SET | ACCESS_FLAG_INSTANCE;
        let set = desc.access(second.data, model.data, id("w"), flags);
        assert_eq!(set as usize, read, "{what}: w set for the instance");
        assert!(second.holds(set) && second.param_given(id("w")), "{what}: w set");

        // without ACCESS_FLAG_INSTANCE: the value of the model, which ACCESS_FLAG_SET gives
        for name in of_model {
            let read = desc.access(first.data, model.data, id(name), ACCESS_FLAG_READ);
            assert!(model.holds(read), "{what}: {name} of the model");
            assert!(!model.param_given(id(name)), "{what}: {name} is given after a read");
            let set = desc.access(first.data, model.data, id(name), ACCESS_FLAG_SET);
            assert_eq!(set, read, "{what}: {name} set for the model");
            assert!(model.param_given(id(name)), "{what}: {name} is not given after a set");
            assert!(!first.param_given(id(name)), "{what}: {name} is given for the instance");
        }
    }
    Ok(())
}

/// Without an instance there is no value that an instance works with: with `inst` NULL
/// and `ACCESS_FLAG_INSTANCE`, `access` returns NULL for every parameter of the model, for
/// one that follows the instance as for one that has one value for the model, and with
/// `ACCESS_FLAG_SET` besides. Without `ACCESS_FLAG_INSTANCE` the instance does not count:
/// the pointer is the one that the call with an instance returns.
pub fn access_null_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // parameters of the model that follow the instance: reals, an integer, strings and an
    // array of each
    let kept = ["p", "cap", "n", "mult", "t", "u", "c", "m", "names"];
    // parameters of the model that have one value for the model
    let plain = ["g", "j", "label"];
    let of_instance = ["$mfactor", "w", "k", "s"];

    // the answers of both passes that are not NULL where NULL is expected: the pass, the
    // parameter, the flags and the pointer
    let mut not_null: Vec<(bool, &str, u32, usize)> = Vec::new();
    for compact in [true, false] {
        let desc = access_module("null_instance", "pa", compact)?;
        let id = |name| desc.param_id(name);
        let what = format!("compact={compact}");
        let model = model_with(desc, &[])?;
        let (instance, _sim) =
            instance_with(&model, &[("w", Real(4.0)), ("k", Int(5)), ("s", Str(c"two"))])?;
        let no_instance = ptr::null_mut();

        // with ACCESS_FLAG_INSTANCE: NULL for every parameter of the model, and nothing is
        // given
        for name in kept.into_iter().chain(plain) {
            for flags in [ACCESS_FLAG_INSTANCE, ACCESS_FLAG_SET | ACCESS_FLAG_INSTANCE] {
                let ptr = desc.access(no_instance, model.data, id(name), flags);
                if !ptr.is_null() {
                    not_null.push((compact, name, flags, ptr as usize));
                }
                assert!(!model.param_given(id(name)), "{what}: {name} is given for the model");
            }
        }
        // the instance has its values, as the calls with it give them
        assert_real(&what, &instance, &model, "p", 8.0);
        assert_real(&what, &instance, &model, "cap", 24.0);
        assert_int(&what, &instance, &model, "n", 10);
        assert_real(&what, &instance, &model, "mult", 2.0);
        assert_str(&what, &instance, &model, "t", "two");
        assert_str(&what, &instance, &model, "u", "big");
        let c = instance.real_array_param(&model, id("c"));
        assert_eq!(c, Some(vec![7.0, 4.0, -4.0]), "{what}");
        let m = instance.int_array_param(&model, id("m"));
        assert_eq!(m, Some(vec![5, -4]), "{what}");
        let names = instance.str_array_param(&model, id("names"));
        assert_eq!(names, Some(vec!["first", "two"]), "{what}");

        // without ACCESS_FLAG_INSTANCE the instance does not count: the pointer is the one
        // that the call with an instance returns, to the value of the model, and
        // ACCESS_FLAG_SET gives the parameter for the model
        for name in of_instance.into_iter().chain(plain).chain(kept) {
            let given = instance.param_given(id(name));
            let read = desc.access(instance.data, model.data, id(name), ACCESS_FLAG_READ);
            assert!(model.holds(read), "{what}: {name} of the model");
            let ptr = desc.access(no_instance, model.data, id(name), ACCESS_FLAG_READ);
            assert_eq!(ptr, read, "{what}: {name} read without an instance");
            assert!(!model.param_given(id(name)), "{what}: {name} is given after a read");
            let ptr = desc.access(no_instance, model.data, id(name), ACCESS_FLAG_SET);
            assert_eq!(ptr, read, "{what}: {name} set without an instance");
            assert!(model.param_given(id(name)), "{what}: {name} is not given after a set");
            let set = desc.access(instance.data, model.data, id(name), ACCESS_FLAG_SET);
            assert_eq!(set, read, "{what}: {name} set with an instance");
            assert_eq!(instance.param_given(id(name)), given, "{what}: {name} of the instance");
        }
    }
    let expected: Vec<(bool, &str, u32, usize)> = Vec::new();
    assert_eq!(
        not_null, expected,
        "access with ACCESS_FLAG_INSTANCE and without an instance: (compact, parameter, flags, \
         pointer) of the answers that are not NULL"
    );
    Ok(())
}

/// The declarations of the module of [`const_accepted`]: what the default value and the
/// range of a parameter and the value of a local parameter may read beside numbers and the
/// parameters before them, and variables whose initial value reads what an instance has
/// (`$temperature`, `$vt`, `$abstime`, `$port_connected`, an analog function that reads
/// one): a variable is no parameter.
const CONST_DECLS: &str = r#"`include "disciplines.vams"
module pc(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    parameter real q = 3.0;
    localparam real lq = 2.0;
    aliasparam qa = q;
    analog function real twice;
        input x;
        real x;
        twice = 2.0 * x;
    endfunction
    analog function real vt_of;
        input x;
        real x;
        vt_of = $vt(x);
    endfunction
    analog function real given;
        input x;
        real x;
        given = $param_given(q) ? x : 2.0 * x;
    endfunction
    analog function real sim;
        input x;
        real x;
        sim = x * $simparam("x", 1.0);
    endfunction
    analog function real ft;
        input x;
        real x;
        ft = x * $temperature;
    endfunction
    // what the analog block may call and the value of a parameter may not
    analog function real fan;
        input x;
        real x;
        fan = analysis("dc") ? x : 2.0 * x;
    endfunction
    analog function real fnames;
        input x;
        real x;
        fnames = analysis("ac", "noise") ? x : 2.0 * x;
    endfunction
    // a parameter that is declared before the function, and one after it
    analog function real fq;
        input x;
        real x;
        fq = x * q;
    endfunction
    analog function real fpost;
        input x;
        real x;
        fpost = x * post;
    endfunction
    analog function real given_post;
        input x;
        real x;
        given_post = $param_given(post) ? x : 2.0 * x;
    endfunction
    // the thermal voltage at a temperature that is given
    parameter real vt_300 = $vt(300);
    (* type = "instance" *) parameter real vt_inst = $vt(300.0);
    parameter real vt_q = $vt(q);
    localparam real vt_local = $vt(q);
    parameter real vt_fun = vt_of(q);
    // whether a parameter is given
    parameter real given_q = $param_given(q) ? 1.0 : 2.0;
    parameter integer given_int = $param_given(q);
    parameter real given_fun = given(1.0);
    // a parameter of the simulator
    parameter real sim_x = $simparam("x", 1.0);
    parameter real sim_fun = sim(3.0);
    // the hierarchical system parameters
    parameter real mult = $mfactor;
    parameter real xpos = $xposition;
    parameter real ypos = $yposition;
    parameter real ang = $angle;
    parameter real hf = $hflip;
    parameter real vf = $vflip;
    // a function of constants, the parameters before it
    parameter real fun = twice(2.0);
    parameter real of_q = q * 2;
    parameter real of_lq = lq * 2;
    parameter real of_qa = qa * 2;
    parameter real arr[0:1] = '{$vt(300), twice(q)};
    // ranges
    parameter real lower = 1.0 from [$vt(300):inf);
    parameter real value = 1.0 exclude $vt(300);
    parameter real given_lower = 3.0 from [($param_given(q) ? 1.0 : 2.0):inf);
    // a function that reads a parameter that is declared before the one with the call, and
    // one that asks whether a later one is given
    parameter real of_fq = fq(2.0);
    parameter real of_given_post = given_post(1.0);
    parameter real post = 4.0;
    parameter real after_post = fpost(1.0);
    localparam real local_post = fpost(2.0);
    // variables
    real x_post = fpost(1.0);
    real x_t = $temperature;
    real x_v = $vt;
    real x_a = $abstime;
    real x_c = $port_connected(c) ? 1.0 : 2.0;
    real x_f = ft(2.0);
"#;

/// What an instance of the module of [`const_accepted`] reads: the name of the output
/// variable `o_<name>` that holds a value, and the value
const CONST_READS: [(&str, &str); 37] = [
    ("vt_300", "vt_300"),
    ("vt_inst", "vt_inst"),
    ("vt_q", "vt_q"),
    ("vt_local", "vt_local"),
    ("vt_fun", "vt_fun"),
    ("given_q", "given_q"),
    ("given_int", "given_int"),
    ("given_fun", "given_fun"),
    ("sim_x", "sim_x"),
    ("sim_fun", "sim_fun"),
    ("mult", "mult"),
    ("xpos", "xpos"),
    ("ypos", "ypos"),
    ("ang", "ang"),
    ("hf", "hf"),
    ("vf", "vf"),
    ("fun", "fun"),
    ("of_q", "of_q"),
    ("of_lq", "of_lq"),
    ("of_qa", "of_qa"),
    ("arr0", "arr[0]"),
    ("arr1", "arr[1]"),
    ("lower", "lower"),
    ("value", "value"),
    ("given_lower", "given_lower"),
    ("x_t", "x_t"),
    ("x_v", "x_v"),
    ("x_c", "x_c"),
    ("x_f", "x_f"),
    ("of_fq", "of_fq"),
    ("of_given_post", "of_given_post"),
    ("after_post", "after_post"),
    ("local_post", "local_post"),
    ("x_post", "x_post"),
    ("an_dc", "fan(1.0)"),
    ("an_ac", "fnames(1.0)"),
    ("chain40", "chain40"),
];

fn const_source() -> String {
    let mut src = String::from(CONST_DECLS);
    // a function that calls a function, 40 deep, none of which reads anything but its argument
    src += &function_chain(40, "f1 = 2.0 * x;");
    src += "    parameter real chain40 = f40(1.0);\n";
    for (name, _) in CONST_READS {
        src += &format!("    (* desc = \"{name}\" *) real o_{name};\n");
    }
    src += "    (* desc = \"x_a\" *) real o_x_a;\n    analog begin\n";
    for (name, read) in CONST_READS {
        src += &format!("        o_{name} = {read};\n");
    }
    src += "        o_x_a = x_a;\n        I(a, b) <+ q * V(a, b);\n        I(c, b) <+ V(c, b);\n";
    src + "    end\nendmodule\n"
}

/// The conditions of an instance of the module of [`const_accepted`]
#[derive(Clone, Copy)]
struct ConstSet {
    /// `q` on the line of the model
    q: Option<f64>,
    /// `$mfactor` on the line of the instance
    mfactor: Option<f64>,
    temperature: f64,
    /// The ports that are connected, from the first one
    ports: u32,
}

impl ConstSet {
    /// The value that `name` of [`CONST_READS`] has for the instance
    fn value(&self, name: &str) -> f64 {
        // what the compiler has for the thermal voltage: k/q times the temperature
        let vt = |temperature: f64| 1.3806488e-23 / 1.602176565e-19 * temperature;
        let q = self.q.unwrap_or(3.0);
        let given = if self.q.is_some() { 1.0 } else { 2.0 };
        match name {
            "vt_300" | "vt_inst" | "arr0" => vt(300.0),
            "vt_q" | "vt_local" | "vt_fun" => vt(q),
            "given_q" | "given_fun" => given,
            "given_int" => 2.0 - given,
            // no simulator has the parameter x where the model is set up
            "sim_x" => 1.0,
            "sim_fun" => 3.0,
            "mult" => self.mfactor.unwrap_or(1.0),
            "xpos" | "ypos" | "ang" => 0.0,
            "hf" | "vf" | "lower" | "value" => 1.0,
            "fun" | "of_lq" => 4.0,
            "of_q" | "of_qa" | "arr1" => 2.0 * q,
            "given_lower" => 3.0,
            "x_t" => self.temperature,
            "x_v" => vt(self.temperature),
            "x_c" if self.ports == 3 => 1.0,
            "x_c" => 2.0,
            "x_f" => 2.0 * self.temperature,
            "of_fq" => 2.0 * q,
            // `post` is not given; the instance is evaluated for an operating point
            "of_given_post" | "an_ac" => 2.0,
            "after_post" | "x_post" => 4.0,
            "local_post" => 8.0,
            "an_dc" => 1.0,
            // 2 from the first function and 1 from each of the 39 above it
            "chain40" => 41.0,
            _ => unreachable!("{name}"),
        }
    }
}

/// What the default value and the range of a parameter read beside numbers and the
/// parameters before them, with the values of the table of the scout of this change: the
/// thermal voltage at a temperature that is given (`$vt(300)`, `$vt(q)`), `$param_given`,
/// `$simparam`, the six hierarchical system parameters, an analog function of these,
/// another parameter, a local parameter and an alias. And a variable is no parameter: its
/// initial value reads `$temperature`, `$vt`, `$abstime` and `$port_connected` of the
/// instance, as it did.
///
/// And what stays as it was where a function is refused for what it reads
/// ([`const_function_refused`]): a function that reads a parameter that is declared before
/// the parameter with the call (also where the function stands above both), one that asks
/// with `$param_given` for a parameter that is declared after it, a chain of 40 functions
/// that read their argument only, a function that reads any parameter in the initial value
/// of a variable, and `analysis()` in a function that the analog block calls.
pub fn const_accepted() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let base = ConstSet { q: None, mfactor: None, temperature: 300.15, ports: 3 };
    let sets = [
        base,
        ConstSet { q: Some(5.0), ..base },
        ConstSet { q: Some(3.0), ..base },
        ConstSet { mfactor: Some(2.0), ..base },
        ConstSet { temperature: 400.0, ..base },
        ConstSet { temperature: 77.5, q: Some(1e3), ..base },
        ConstSet { ports: 2, ..base },
    ];

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_param_const_accepted_{compact}.va"));
        std::fs::write(&root_file, const_source())?;
        let desc = module(compile_and_load_modules(&root_file, compact), "pc");
        assert_eq!(desc.num_terminals, 3, "compact={compact}");

        // a model with `given` on its line, and an instance of it under `set`, evaluated
        // once at the time `abstime`
        let instance_of = |set: &ConstSet, given: &[(&str, f64)], abstime: f64| {
            let model = desc.new_model();
            for &(name, val) in given {
                model.set_real_param(desc.param_id(name), val);
            }
            if let Some(q) = set.q {
                model.set_real_param(desc.param_id("q"), q);
            }
            model.process_params()?;
            let mut instance = model.new_instance();
            if let Some(mfactor) = set.mfactor {
                instance.set_real_param(desc.param_id("$mfactor"), mfactor);
            }
            let mut sim = instance.mock_simulation(&model, set.ports, set.temperature)?;
            sim.abstime = abstime;
            sim.set_voltage("a", 1.0);
            sim.set_voltage("b", 0.0);
            instance.eval(&model, &mut sim, OP);
            Ok::<_, anyhow::Error>((model, instance))
        };

        for (n, set) in sets.iter().enumerate() {
            let (model, instance) = instance_of(set, &[], 0.0)?;
            for (name, _) in CONST_READS {
                let val = instance.real_opvar(&model, desc.opvar_id(&format!("o_{name}")));
                let exp = set.value(name);
                assert!(
                    (val - exp).abs() <= 1e-14 * exp.abs(),
                    "compact={compact} set {n}: {name} is {val:e}, expected {exp:e}"
                );
            }
        }
        // the number of the table
        let (model, instance) = instance_of(&base, &[], 0.0)?;
        let vt_300 = instance.real_opvar(&model, desc.opvar_id("o_vt_300"));
        assert_eq!(vt_300, 0.025851997154882865, "compact={compact}: $vt(300)");
        assert_eq!(model.real_param(desc.param_id("vt_300")), vt_300, "compact={compact}");

        // the initial value of a variable that reads $abstime: the time of the evaluation
        for abstime in [0.0, 2.5, 1e-9] {
            let (model, instance) = instance_of(&base, &[], abstime)?;
            let x_a = instance.real_opvar(&model, desc.opvar_id("o_x_a"));
            assert_eq!(x_a, abstime, "compact={compact}: real x_a = $abstime;");
        }

        // The ranges. lower from [$vt(300):inf), value exclude $vt(300), and given_lower
        // from [1:inf) where q is given and from [2:inf) where it is not.
        let refused = |set: &ConstSet, name: &str, val: f64| {
            let Err(err) = instance_of(set, &[(name, val)], 0.0) else { return false };
            let expected = format!("value supplied for parameter '{name}' is out of bounds");
            assert_eq!(format!("{err}"), expected, "compact={compact} {name}={val:e}");
            true
        };
        let q_given = ConstSet { q: Some(3.0), ..base };
        for (set, name, val, expected) in [
            (base, "lower", 0.02, true),
            (base, "lower", vt_300 * (1.0 - 1e-15), true),
            (base, "lower", vt_300, false),
            (base, "lower", 0.03, false),
            (base, "value", vt_300, true),
            (base, "value", vt_300 * (1.0 + 1e-15), false),
            (base, "value", 0.02, false),
            (base, "given_lower", 1.5, true),
            (base, "given_lower", 2.0, false),
            (q_given, "given_lower", 1.5, false),
            (q_given, "given_lower", 0.5, true),
        ] {
            assert_eq!(
                refused(&set, name, val),
                expected,
                "compact={compact} q given={}: {name}={val:e} is refused",
                set.q.is_some()
            );
        }
    }
    Ok(())
}

/// The reads that the default value and the range of a parameter and the value of a local
/// parameter are refused for (the expression, and the functions it calls): `$temperature`,
/// `$vt` without an argument, `$abstime` and `$port_connected`, alone, in an arm of `?:`,
/// in the argument of a function of the language, and through one and two analog
/// functions (which have no ports to ask for).
fn const_refused_reads() -> Vec<(String, String)> {
    let mut reads = Vec::new();
    for call in ["$temperature", "$vt", "$abstime", "$port_connected(c)"] {
        reads.push((call.to_owned(), String::new()));
        reads.push((format!("((q > 0) ? 1.0 : {call})"), String::new()));
        reads.push((format!("exp({call})"), String::new()));
        if call == "$port_connected(c)" {
            continue;
        }
        let f1 = format!(
            "    analog function real f1;\n        input x;\n        real x;\n        f1 = x * {call};\n    endfunction\n"
        );
        let f2 = "    analog function real f2;\n        input x;\n        real x;\n        f2 = 2.0 * f1(x);\n    endfunction\n";
        reads.push(("f1(1.0)".to_owned(), f1.clone()));
        reads.push(("f2(1.0)".to_owned(), f1 + f2));
    }
    // the thermal voltage at a temperature that is refused
    reads.push(("$vt($temperature)".to_owned(), String::new()));
    reads
}

/// The places of a read of [`const_refused_reads`], which stands for `E`: the declaration
/// of the parameter `pp`, and what the analog block reads (`q` is another parameter: `pp`
/// is not used)
const CONST_REFUSED_PLACES: [(&str, &str); 12] = [
    ("parameter real pp = E;", "pp"),
    ("(* type = \"instance\" *) parameter real pp = E;", "pp"),
    ("parameter integer pp = E;", "pp"),
    ("parameter real pp[0:1] = '{E, 1.0};", "pp[0]"),
    ("localparam real pp = E;", "pp"),
    ("parameter real pp = 1.0 from [E:inf);", "pp"),
    ("parameter real pp = 1.0 from (-inf:E];", "pp"),
    ("parameter real pp = 1.0 exclude E;", "pp"),
    ("parameter real pp = 1.0 exclude [E:1k];", "pp"),
    ("(* type = \"instance\" *) parameter real pp = 1.0 from [E:inf);", "pp"),
    ("localparam real pp = 1.0 from [E:inf);", "pp"),
    ("parameter real pp = E;", "q"),
];

/// What the compiler does with `root_file` if it does not refuse it with its diagnostics,
/// as it refuses any source that is not Verilog-A: it compiles it, it ends with an error
/// that is no diagnostic, or it panics (the message).
fn not_refused(root_file: &camino::Utf8Path, compact: bool) -> Option<String> {
    not_refused_with_library(root_file, compact).0
}

/// [`not_refused`], and the library where the compiler has written one: a test that goes
/// on with the modules loads them from it, and the source is not compiled a second time
fn not_refused_with_library(
    root_file: &camino::Utf8Path,
    compact: bool,
) -> (Option<String>, Option<Utf8PathBuf>) {
    let opts = crate::compile_opts(root_file, compact);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| openvaf::compile(&opts)));
    match res {
        Ok(Ok(openvaf::CompilationTermination::FatalDiagnostic)) => (None, None),
        Ok(Ok(openvaf::CompilationTermination::Compiled { lib_file })) => {
            (Some("compiled".to_owned()), Some(lib_file))
        }
        Ok(Err(err)) => (Some(format!("error: {err:#}")), None),
        Err(panic) => {
            let msg = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("no message");
            (Some(format!("panic: {msg}")), None)
        }
    }
}

/// The modules of the library `lib_file` that a compile has written, loaded
fn modules_of(lib_file: &camino::Utf8Path) -> &'static [OsdiDescriptor] {
    unsafe { crate::load::load_osdi_lib(lib_file).unwrap() }
}

/// A parameter whose default value or range, and a local parameter whose value, reads
/// `$temperature`, `$vt` without an argument, `$abstime` or `$port_connected`, or calls an
/// analog function that does, is refused as any source that is not Verilog-A is, with `-s`
/// and without, in every place of [`CONST_REFUSED_PLACES`]: the compiler does not panic
/// and leaves no file beside the source. (The value of a parameter is computed where the
/// model is set up, which has none of the four; the errors are in the UI test
/// `param_const_errors`.)
pub fn const_refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let reads = const_refused_reads();
    // the sources that are not refused, or that leave a file: what happened instead
    let mut wrong = Vec::new();
    let mut count = 0;
    for compact in [true, false] {
        for (n, (read, functions)) in reads.iter().enumerate() {
            for (m, (decl, used)) in CONST_REFUSED_PLACES.iter().enumerate() {
                let decl = decl.replace('E', read);
                let src = format!(
                    "`include \"disciplines.vams\"\nmodule m(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    parameter real q = 3.0;\n{functions}    {decl}\n    analog begin\n        I(a, b) <+ {used} * V(a, b);\n        I(c, b) <+ V(c, b);\n    end\nendmodule\n"
                );
                let stem = format!("openvaf_param_const_refused_{n}_{m}_{compact}");
                let root_file = dir.join(format!("{stem}.va"));
                std::fs::write(&root_file, src)?;
                let mut outcome = not_refused(&root_file, compact);
                std::fs::remove_file(&root_file)?;
                // what the compiler has left beside the source: nothing
                let prefix = format!("{stem}.");
                for entry in std::fs::read_dir(&dir)? {
                    let entry = entry?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with(&prefix) {
                        std::fs::remove_file(entry.path())?;
                        let outcome = outcome.get_or_insert_with(|| "refused".to_owned());
                        outcome.push_str(&format!(", left {name}"));
                    }
                }
                count += 1;
                if let Some(outcome) = outcome {
                    let mode = if compact { "" } else { " (-s)" };
                    wrong.push(format!("`{decl}`{mode}: {outcome}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} sources are not refused with an error:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    Ok(())
}

/// A source of [`const_reported_at`]
struct ReportedAt {
    name: &'static str,
    source: &'static str,
    /// Its errors: the message, the line of text that the error is reported on, and where
    /// that line is: its number and the column in the file as it was written, or `None`
    /// for a line of the text that the instantiations of the file are flattened to
    errors: &'static [(&'static str, &'static str, Option<(u32, u32)>)],
}

const CONST_REPORTED_AT: [ReportedAt; 4] = [
    // a value in an instantiation
    ReportedAt {
        name: "value",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    parameter real q = 3.0;
    parameter real pp = 1.0;
    leaf #(.g($temperature)) x1(a, b);
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[(
            "'$temperature' is not allowed in constants",
            "parameter real x1__g = $temperature;",
            None,
        )],
    },
    // a value in the instantiation of an array of two instances: one call
    ReportedAt {
        name: "array",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    parameter real q = 3.0;
    parameter real pp = 1.0;
    leaf #(.g($abstime)) x1[0:1] (a, b);
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[
            ("'$abstime' is not allowed in constants", "parameter real x1_0__g = $abstime;", None),
            ("'$abstime' is not allowed in constants", "parameter real x1_1__g = $abstime;", None),
        ],
    },
    // a read that a macro brings
    ReportedAt {
        name: "macro",
        source: r#"`define TT $temperature
`include "disciplines.vams"
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    parameter real q = 3.0;
    parameter real pp = `TT;
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[(
            "'$temperature' is not allowed in constants",
            "`define TT $temperature",
            Some((1, 12)),
        )],
    },
    // a read in the module of an instance
    ReportedAt {
        name: "module",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = $temperature;
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    parameter real q = 3.0;
    parameter real pp = 1.0;
    leaf x1(a, b);
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[(
            "'$temperature' is not allowed in constants",
            "parameter real g = $temperature;",
            Some((5, 24)),
        )],
    },
];

/// The errors that the compiler reports for `root_file`: the message of each, its place
/// (`/<file>:<line>:<column>`, without the folder) and the line of text there
fn reported_errors(
    root_file: &camino::Utf8Path,
    compact: bool,
) -> Result<Vec<(String, String, String)>> {
    Ok(errors_of(&reported_diagnostics(root_file, compact)?))
}

/// The diagnostics that the compiler reports for `root_file`, as the UI tests record them
fn reported_diagnostics(root_file: &camino::Utf8Path, compact: bool) -> Result<String> {
    let path = openvaf::AbsPathBuf::assert(root_file.canonicalize()?);
    let mut db = hir::CompilationDB::new_fs(path, &[], &[], &[])?;
    db.set_full_semantics_flag(!compact)?;
    Ok(db.compilation_unit().test_diagnostics(&db))
}

/// The errors of `diagnostics`, see [`reported_errors`]
fn errors_of(diagnostics: &str) -> Vec<(String, String, String)> {
    let mut errors = Vec::new();
    let mut lines = diagnostics.lines();
    while let Some(line) = lines.next() {
        let Some(message) = line.strip_prefix("error: ") else { continue };
        // "   --> /<file>:<line>:<column>", "    |", "<line> | <text>"
        let place = lines.next().and_then(|line| line.split_once("--> ")).map_or("", |it| it.1);
        let text = lines.nth(1).and_then(|line| line.split_once(" | ")).map_or("", |it| it.1);
        errors.push((message.to_owned(), place.to_owned(), text.trim().to_owned()));
    }
    errors
}

/// Where the error is reported if the read is not written in the declaration of the
/// parameter. A value in an instantiation (`leaf #(.g($temperature)) x1(a, b);`) is the
/// default value of a parameter of the text that the instantiations of the file are
/// flattened to: the error is reported there, as the one of `.g(V(a))` is, and once for
/// each instance of an array. A read that a macro brings is reported at the definition of
/// the macro, and a read in the module of an instance in that module. Each source is
/// refused as any source that is not Verilog-A is, with `-s` and without: the compiler
/// does not panic and leaves no file beside the source.
pub fn const_reported_at() -> Result<()> {
    reported_at("openvaf_param_const_reported_at", &CONST_REPORTED_AT)
}

/// The sources `cases` are refused with their errors, each at its place; `prefix` starts
/// the names of the files. See [`const_reported_at`].
fn reported_at(prefix: &str, cases: &[ReportedAt]) -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [true, false] {
        for case in cases {
            let stem = format!("{prefix}_{}_{compact}", case.name);
            let root_file = dir.join(format!("{stem}.va"));
            std::fs::write(&root_file, case.source)?;
            let outcome = not_refused(&root_file, compact);
            let reported = reported_errors(&root_file, compact)?;
            std::fs::remove_file(&root_file)?;
            // what the compiler has left beside the source: nothing
            let prefix = format!("{stem}.");
            let mut left = Vec::new();
            for entry in std::fs::read_dir(&dir)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with(&prefix) {
                    std::fs::remove_file(entry.path())?;
                    left.push(name);
                }
            }
            let what = format!("{} compact={compact}", case.name);
            assert_eq!(outcome, None, "{what}: not refused with an error");
            assert!(left.is_empty(), "{what}: left {left:?}");

            // finding 8, queued: an array of two instances has two errors for one call
            assert_eq!(reported.len(), case.errors.len(), "{what}: {reported:?}");
            for ((message, place, text), (exp_message, exp_text, exp_place)) in
                reported.iter().zip(case.errors)
            {
                assert_eq!(message, exp_message, "{what}");
                assert_eq!(text, exp_text, "{what}: the line at {place}");
                match exp_place {
                    Some((line, column)) => {
                        assert_eq!(place, &format!("/{stem}.va:{line}:{column}"), "{what}")
                    }
                    // finding 8, queued: the place is one of the flattened text, not of
                    // the file as it was written
                    None => assert!(
                        place.starts_with(&format!("/{stem}.va__elaborated.va:")),
                        "{what}: reported at {place}"
                    ),
                }
            }
        }
    }
    Ok(())
}

/// The analog functions `f1` to `f<len>`: `f1` has the statement `body`, and each of the
/// others calls the one before it
fn function_chain(len: usize, body: &str) -> String {
    let mut functions = format!(
        "    analog function real f1;\n        input x;\n        real x;\n        {body}\n    endfunction\n"
    );
    for k in 2..=len {
        functions += &format!(
            "    analog function real f{k};\n        input x;\n        real x;\n        f{k} = f{}(x) + 1.0;\n    endfunction\n",
            k - 1
        );
    }
    functions
}

/// The note of the error at a call of `f<len>` of [`function_chain`] whose `f1` reads
/// `name`: "note: 'f3' calls 'f2', which calls 'f1', which reads 'analysis'"
fn chain_note(len: usize, name: &str) -> String {
    let mut note = format!("note: 'f{len}'");
    for k in (1..len).rev() {
        note += if k == len - 1 { " calls " } else { ", which calls " };
        note += &format!("'f{k}'");
    }
    note += if len == 1 { " reads " } else { ", which reads " };
    note + &format!("'{name}'")
}

/// What the compiler does with the source `src`, written to `<dir>/<stem>.va`: `None` if
/// it refuses it with its diagnostics, else what it does instead ([`not_refused`]); the
/// diagnostics; and the files that it has left beside the source. All of them are removed.
/// The file name of the library that the compiler writes for the source `{stem}.va`
fn library_name(stem: &str, compact: bool) -> String {
    crate::lib_file_of(camino::Utf8Path::new(&format!("{stem}.va")), compact).into_string()
}

fn outcome_of(
    dir: &camino::Utf8Path,
    stem: &str,
    src: &str,
    compact: bool,
) -> Result<(Option<String>, String, Vec<String>)> {
    let root_file = dir.join(format!("{stem}.va"));
    std::fs::write(&root_file, src)?;
    let outcome = not_refused(&root_file, compact);
    // a source that the compiler panics for has no diagnostics to ask for
    let diagnostics = match &outcome {
        Some(outcome) if outcome.starts_with("panic") => String::new(),
        _ => reported_diagnostics(&root_file, compact)?,
    };
    std::fs::remove_file(&root_file)?;
    let prefix = format!("{stem}.");
    let mut left = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&prefix) {
            std::fs::remove_file(entry.path())?;
            left.push(name);
        }
    }
    Ok((outcome, diagnostics, left))
}

/// The line and the column of the first `text` in `src`, both counted from 1
fn place_of(src: &str, text: &str) -> (usize, usize) {
    let at = src.find(text).unwrap_or_else(|| panic!("{text} is in the source"));
    place_at(src, at)
}

/// The line and the column of the byte `at` of `src`, both counted from 1
fn place_at(src: &str, at: usize) -> (usize, usize) {
    let line_start = src[..at].rfind('\n').map_or(0, |nl| nl + 1);
    (src[..at].matches('\n').count() + 1, at - line_start + 1)
}

/// What is wrong with the diagnostics of a source that has the errors `expected` (the
/// message and the place of each, in their order) and nothing else, no note among them.
/// `None` if nothing is.
fn not_these_errors(diagnostics: &str, expected: &[(String, String)]) -> Option<String> {
    let found: Vec<(String, String)> =
        errors_of(diagnostics).into_iter().map(|(message, at, _)| (message, at)).collect();
    let notes =
        diagnostics.lines().filter(|line| line.trim_start().starts_with("= note: ")).count();
    let warnings = diagnostics.lines().filter(|line| line.starts_with("warning")).count();
    if found == expected && notes == 0 && warnings == 0 {
        return None;
    }
    Some(format!("reported {found:?}, notes: {notes}, warnings: {warnings}"))
}

/// What is wrong with the diagnostics of a source that has one error and nothing else:
/// `message` at `place`, with the notes `notes` in their order. `None` if nothing is.
fn not_the_one_error(
    diagnostics: &str,
    message: &str,
    place: &str,
    notes: &[String],
) -> Option<String> {
    let errors = errors_of(diagnostics);
    let found: Vec<&str> = diagnostics
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("= "))
        .filter(|note| note.starts_with("note: "))
        .collect();
    let one = matches!(&errors[..], [(error, at, _)] if error == message && at == place);
    let only = diagnostics.lines().filter(|line| line.starts_with("warning")).count() == 0;
    if one && only && found.iter().eq(notes.iter()) {
        return None;
    }
    let reported: Vec<_> =
        errors.iter().map(|(message, at, _)| format!("{at} {message}")).collect();
    Some(format!("reported {reported:?} with the notes {found:?}, warnings: {}", !only))
}

/// A read that a function makes, for which the value of a parameter that calls the
/// function is refused
struct FunctionRead {
    /// The functions that stand above `f1`, for `f1` to call
    helpers: &'static str,
    /// The statement of the function `f1`, which makes the read
    body: &'static str,
    /// What is declared after the parameter with the call
    after: &'static str,
    /// The error at the call; `'P'` stands for the name of the parameter
    message: &'static str,
    /// What is read, as the note of the error names it
    name: &'static str,
    /// Whether the initial value of a variable is refused for it as well
    variable: bool,
}

const ANALYSIS_REFUSED: &str = "analysis function 'analysis' is not allowed in constants";
const TABLE_REFUSED: &str = "'$table_model' is not allowed in constants";
const LATER_REFUSED: &str = "definition of 'P' references parameter 'q2' defined afterwards";

/// A function that takes an array
const FSUM: &str =
    "    analog function real fsum;\n        input v;\n        real v[0:1];\n        fsum = v[0] + v[1];\n    endfunction\n";
/// An array parameter that is declared after the parameter with the call
const LATER_ARRAY: &str = "    parameter real q2[0:1] = '{1.0, 2.0};\n";

/// The reads of [`const_function_refused`]: `analysis()` with one name and with two,
/// `$table_model` and a parameter and a local parameter that are declared after the
/// parameter with the call (the compiler of record, commit e2c111d3, ended with a panic for
/// each); and reads that it removed and compiled, which are refused as well: in an arm that
/// the argument of the call does not take, in an arm that nothing takes, in the arm of `?:`
/// that is not taken, and for a variable that the function does not use.
///
/// The other functions that the compiler calls analysis functions, `ac_stim`,
/// `white_noise`, `flicker_noise`, `noise_table` and `noise_table_log` (the compiler of
/// record compiled the four noise functions and refused `ac_stim` with another message),
/// also in an arm that the argument does not take. And an array parameter that is declared
/// after the parameter with the call, read as a whole: as an argument, assigned to an
/// array of the function, a local array, one with two ranges, and one that the function
/// does not use (a panic of the compiler of record for each).
const FUNCTION_READS: [FunctionRead; 29] = [
    FunctionRead {
        helpers: "",
        body: "f1 = analysis(\"dc\") ? x : 2.0 * x;",
        after: "",
        message: ANALYSIS_REFUSED,
        name: "analysis",
        variable: true,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = analysis(\"ac\", \"noise\") ? x : 2.0 * x;",
        after: "",
        message: ANALYSIS_REFUSED,
        name: "analysis",
        variable: true,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = $table_model(x, \"t.tbl\", \"1L\");",
        after: "",
        message: TABLE_REFUSED,
        name: "$table_model",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = x * q2;",
        after: "    parameter real q2 = 4.0;\n",
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = x * q2;",
        after: "    localparam real q2 = 4.0;\n",
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "begin if (x > 100.0) f1 = analysis(\"dc\"); else f1 = x; end",
        after: "",
        message: ANALYSIS_REFUSED,
        name: "analysis",
        variable: true,
    },
    FunctionRead {
        helpers: "",
        body: "begin if (0) f1 = q2; else f1 = x; end",
        after: "    parameter real q2 = 4.0;\n",
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = 1 ? x : $table_model(x, \"t.tbl\", \"1L\");",
        after: "",
        message: TABLE_REFUSED,
        name: "$table_model",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "integer k;\n        begin k = analysis(\"dc\"); f1 = x; end",
        after: "",
        message: ANALYSIS_REFUSED,
        name: "analysis",
        variable: true,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = x + ac_stim(\"ac\", 1.0);",
        after: "",
        message: "analysis function 'ac_stim' is not allowed in constants",
        name: "ac_stim",
        variable: true,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = x + white_noise(1.0, \"n\");",
        after: "",
        message: "analysis function 'white_noise' is not allowed in constants",
        name: "white_noise",
        variable: true,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = x + flicker_noise(1.0, 1.0, \"n\");",
        after: "",
        message: "analysis function 'flicker_noise' is not allowed in constants",
        name: "flicker_noise",
        variable: true,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = x + noise_table('{1.0, 2.0}, \"n\");",
        after: "",
        message: "analysis function 'noise_table' is not allowed in constants",
        name: "noise_table",
        variable: true,
    },
    FunctionRead {
        helpers: "",
        body: "f1 = x + noise_table_log('{1.0, 2.0}, \"n\");",
        after: "",
        message: "analysis function 'noise_table_log' is not allowed in constants",
        name: "noise_table_log",
        variable: true,
    },
    FunctionRead {
        helpers: "",
        body: "begin if (x > 100.0) f1 = white_noise(1.0, \"n\"); else f1 = x; end",
        after: "",
        message: "analysis function 'white_noise' is not allowed in constants",
        name: "white_noise",
        variable: true,
    },
    FunctionRead {
        helpers: FSUM,
        body: "f1 = x * fsum(q2);",
        after: LATER_ARRAY,
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "real t[0:1];\n        begin t = q2; f1 = x * t[1]; end",
        after: LATER_ARRAY,
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    FunctionRead {
        helpers: FSUM,
        body: "f1 = x * fsum(q2);",
        after: "    localparam real q2[0:1] = '{1.0, 2.0};\n",
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "real t[0:1][0:1];\n        begin t = q2; f1 = x * t[1][0]; end",
        after: "    parameter real q2[0:1][0:1] = '{'{1.0, 2.0}, '{3.0, 4.0}};\n",
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "real t[0:1];\n        begin t = q2; f1 = x; end",
        after: LATER_ARRAY,
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    // in the initial value of a variable of the function
    FunctionRead {
        helpers: "",
        body: "real t = $temperature;\n        f1 = x * t;",
        after: "",
        message: "'$temperature' is not allowed in constants",
        name: "$temperature",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "real t = $vt;\n        f1 = x * t;",
        after: "",
        message: "'$vt' is not allowed in constants",
        name: "$vt",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "real t = $abstime;\n        f1 = x * t;",
        after: "",
        message: "'$abstime' is not allowed in constants",
        name: "$abstime",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "real t = q2;\n        f1 = x * t;",
        after: "    parameter real q2 = 4.0;\n",
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "real t = q2[1];\n        f1 = x * t;",
        after: LATER_ARRAY,
        message: "definition of 'P' references parameter 'q2[1]' defined afterwards",
        name: "q2[1]",
        variable: false,
    },
    FunctionRead {
        helpers: FSUM,
        body: "real t = fsum(q2);\n        f1 = x * t;",
        after: LATER_ARRAY,
        message: LATER_REFUSED,
        name: "q2",
        variable: false,
    },
    // of a variable that the function does not use, of one of a named block, and of an
    // element of an array
    FunctionRead {
        helpers: "",
        body: "real t = $temperature;\n        f1 = x;",
        after: "",
        message: "'$temperature' is not allowed in constants",
        name: "$temperature",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body:
            "begin : blk\n            real t = $temperature;\n            f1 = x * t;\n        end",
        after: "",
        message: "'$temperature' is not allowed in constants",
        name: "$temperature",
        variable: false,
    },
    FunctionRead {
        helpers: "",
        body: "real t[0:1] = '{1.0, $abstime};\n        f1 = x * t[1];",
        after: "",
        message: "'$abstime' is not allowed in constants",
        name: "$abstime",
        variable: false,
    },
];

/// The places of a call in the initial value of a variable, as [`CONST_REFUSED_PLACES`] has
/// them for a parameter
const VAR_REFUSED_PLACES: [(&str, &str); 3] =
    [("real pp = E;", "pp"), ("integer pp = E;", "pp"), ("real pp[0:1] = '{E, 1.0};", "pp[0]")];

/// A parameter whose default value or range, and a local parameter whose value, calls an
/// analog function that calls `analysis()`, another analysis function or `$table_model` or
/// reads a parameter that is declared after it (a scalar, or an array as a whole), itself
/// or through 1 and 39 further functions, is refused as any
/// source that is not Verilog-A is, with `-s` and without, in every place of
/// [`CONST_REFUSED_PLACES`]: with one error at the call, whose note names the functions,
/// without a panic and without a file beside the source. So is a variable whose initial
/// value calls a function that calls an analysis function ([`VAR_REFUSED_PLACES`]). The rule goes
/// by the text of the function: a read that is never used or never reached is refused as
/// well ([`FUNCTION_READS`]). (The messages in every place of one module are in the UI
/// tests `param_const_function_errors` and `param_const_function_removed`.)
pub fn const_function_refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    // the sources that are not refused with the one error: what happened instead
    let mut wrong: Vec<(String, String)> = Vec::new();
    let mut count = 0;
    for compact in [true, false] {
        for (n, read) in FUNCTION_READS.iter().enumerate() {
            for len in [1, 2, 40] {
                let call = format!("f{len}(1.0)");
                let head = format!(
                    "`include \"disciplines.vams\"\nmodule m(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    parameter real q = 3.0;\n{}{}",
                    read.helpers,
                    function_chain(len, read.body)
                );
                // a variable is refused for an analysis function only
                let vars = VAR_REFUSED_PLACES.iter().filter(|_| read.variable);
                let places = CONST_REFUSED_PLACES.iter().chain(vars);
                for (m, &(decl, used)) in places.enumerate() {
                    let decl = decl.replace('E', &call);
                    let src = format!(
                        "{head}    {decl}\n{}    analog begin\n        I(a, b) <+ {used} * V(a, b);\n        I(c, b) <+ V(c, b);\n    end\nendmodule\n",
                        read.after
                    );
                    let stem =
                        format!("openvaf_param_const_function_refused_{n}_{len}_{m}_{compact}");
                    let (mut outcome, diagnostics, left) = outcome_of(&dir, &stem, &src, compact)?;
                    if outcome.is_none() {
                        // the call is the first one in the source that has an argument of 1.0
                        let (line, column) = place_of(&src, &call);
                        let place = format!("/{stem}.va:{line}:{column}");
                        let name = if decl.contains("pp[0:1]") { "pp[0]" } else { "pp" };
                        let message = read.message.replace("'P'", &format!("'{name}'"));
                        let notes = [chain_note(len, read.name)];
                        outcome = not_the_one_error(&diagnostics, &message, &place, &notes);
                    }
                    if !left.is_empty() {
                        let outcome = outcome.get_or_insert_with(|| "refused".to_owned());
                        outcome.push_str(&format!(", left {}", left.join(" ")));
                    }
                    count += 1;
                    if let Some(outcome) = outcome {
                        let mode = if compact { "" } else { " (-s)" };
                        let what = format!("`{}` `{decl}` through {len}{mode}", read.body);
                        wrong.push((what, outcome));
                    }
                }
            }
        }
    }
    // how often each outcome was seen, and the first sources of the list
    let mut outcomes: Vec<(&str, usize)> = Vec::new();
    for (_, outcome) in &wrong {
        let kind = outcome.split(", left").next().unwrap_or(outcome);
        match outcomes.iter_mut().find(|(seen, _)| *seen == kind) {
            Some((_, times)) => *times += 1,
            None => outcomes.push((kind, 1)),
        }
    }
    let list: Vec<_> =
        wrong.iter().take(30).map(|(what, outcome)| format!("{what}: {outcome}")).collect();
    assert!(
        wrong.is_empty(),
        "{} of {count} sources are not refused with the one error:\n{outcomes:#?}\nthe first of them:\n{}",
        wrong.len(),
        list.join("\n")
    );
    Ok(())
}

/// The sources of [`const_function_accepted`]: a name, the declarations and what the
/// contribution of the analog block is multiplied with
const FUNCTION_ACCEPTED: [(&str, &str, &str); 16] = [
    // analysis() in a function that the analog block calls
    (
        "analysis_analog",
        "    analog function real g; input x; real x; g = analysis(\"dc\") ? x : 2.0 * x; endfunction\n    parameter real pp = 1.0;\n",
        "pp * g(1.0)",
    ),
    // $table_model in a function that the analog block calls, and that the initial value of
    // a variable calls
    (
        "table_analog",
        "    analog function real g; input x; real x; g = $table_model(x, \"t.tbl\", \"1L\"); endfunction\n    parameter real pp = 1.0;\n",
        "pp * g(1.0)",
    ),
    (
        "table_variable",
        "    analog function real g; input x; real x; g = $table_model(x, \"t.tbl\", \"1L\"); endfunction\n    parameter real pp = 1.0;\n    real xv = g(1.0);\n",
        "pp * xv",
    ),
    // a parameter that is declared after the function, which the analog block calls and
    // which the initial value of a variable calls, above the parameter and below it
    (
        "later_analog",
        "    analog function real g; input x; real x; g = x * q2; endfunction\n    parameter real pp = 1.0;\n    parameter real q2 = 4.0;\n",
        "pp * g(1.0)",
    ),
    (
        "later_variable",
        "    analog function real g; input x; real x; g = x * q2; endfunction\n    parameter real pp = 1.0;\n    parameter real q2 = 4.0;\n    real xv = g(1.0);\n",
        "pp * xv",
    ),
    (
        "variable_above",
        "    analog function real g; input x; real x; g = x * q2; endfunction\n    parameter real pp = 1.0;\n    real xv = g(1.0);\n    parameter real q2 = 4.0;\n",
        "pp * xv",
    ),
    // a parameter that is declared before the one with the call
    (
        "earlier",
        "    parameter real q2 = 4.0;\n    analog function real g; input x; real x; g = x * q2; endfunction\n    parameter real pp = g(1.0);\n",
        "pp",
    ),
    // whether a parameter that is declared afterwards is given
    (
        "given_later",
        "    analog function real g; input x; real x; g = $param_given(q2) ? x : 2.0 * x; endfunction\n    parameter real pp = g(1.0);\n    parameter real q2 = 4.0;\n",
        "pp",
    ),
    // functions that read nothing but their argument
    (
        "plain",
        "    analog function real g; input x; real x; g = 2.0 * x; endfunction\n    parameter real pp = g(1.0);\n",
        "pp",
    ),
    (
        "plain_two",
        "    analog function real g; input x; real x; g = 2.0 * x; endfunction\n    analog function real h; input x; real x; h = g(x) + 1.0; endfunction\n    parameter real pp = h(1.0) from [g(0.25):inf);\n",
        "pp",
    ),
    // an array that is declared after the function and read as a whole, which the analog
    // block calls and which the initial value of a variable calls, above the array
    (
        "later_array_analog",
        "    analog function real fsum; input v; real v[0:1]; fsum = v[0] + v[1]; endfunction\n    analog function real g; input x; real x; g = x * fsum(q2); endfunction\n    parameter real pp = 1.0;\n    parameter real q2[0:1] = '{1.0, 2.0};\n",
        "pp * g(1.0)",
    ),
    (
        "later_array_variable",
        "    analog function real fsum; input v; real v[0:1]; fsum = v[0] + v[1]; endfunction\n    analog function real g; input x; real x; g = x * fsum(q2); endfunction\n    parameter real pp = 1.0;\n    real xv = g(1.0);\n    parameter real q2[0:1] = '{1.0, 2.0};\n",
        "pp * xv",
    ),
    // an element and the whole of a later array in the initial value of a variable itself
    (
        "later_array_variable_direct",
        "    analog function real fsum; input v; real v[0:1]; fsum = v[0] + v[1]; endfunction\n    parameter real pp = 1.0;\n    real xv = q2[1] + fsum(q2);\n    parameter real q2[0:1] = '{1.0, 2.0};\n",
        "pp * xv",
    ),
    // an array that is declared before the parameter with the call
    (
        "earlier_array",
        "    analog function real fsum; input v; real v[0:1]; fsum = v[0] + v[1]; endfunction\n    analog function real g; input x; real x; g = x * fsum(q2); endfunction\n    parameter real q2[0:1] = '{1.0, 2.0};\n    parameter real pp = g(1.0) + fsum(q2) + q2[1];\n",
        "pp",
    ),
    // whether a later array is given, asked in a function, and for an element of it in the
    // parameter itself
    (
        "given_later_array",
        "    analog function real g; input x; real x; g = $param_given(q2) ? x : 2.0 * x; endfunction\n    parameter real pp = g(1.0);\n    parameter real q2[0:1] = '{1.0, 2.0};\n",
        "pp",
    ),
    (
        "given_later_element",
        "    parameter real pp = $param_given(q2[1]) ? 1.0 : 2.0;\n    parameter real q2[0:1] = '{1.0, 2.0};\n",
        "pp",
    ),
];

/// What is compiled as before, without a message, with `-s` and without: `analysis()`,
/// `$table_model` and a parameter that is declared afterwards in a function that the
/// analog block calls; `$table_model` and any parameter in a function that the initial
/// value of a variable calls; for the value of a parameter a function that reads a
/// parameter declared before it, one that asks whether a later one is given, and functions
/// that read nothing but their argument, also 40 of them that call each other. (The values
/// of those that a test can set up are in [`const_accepted`].) And with an array
/// parameter: one that is declared afterwards and read as a whole in a function that the
/// analog block or the initial value of a variable calls, or in that initial value
/// itself; one that is declared before the parameter; and `$param_given` of a later array
/// in a function and of an element of it in the parameter. (The values are in
/// [`const_array_accepted`].)
pub fn const_function_accepted() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let chain = function_chain(40, "f1 = 2.0 * x;") + "    parameter real pp = f40(1.0);\n";
    let sources = FUNCTION_ACCEPTED.iter().copied().chain([("plain_chain", &*chain, "pp")]);
    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (name, decls, used) in sources.clone() {
            let src = format!(
                "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n{decls}    analog I(a, b) <+ {used} * V(a, b);\nendmodule\n"
            );
            let stem = format!("openvaf_param_const_function_accepted_{name}_{compact}");
            let (outcome, diagnostics, left) = outcome_of(&dir, &stem, &src, compact)?;
            let library = library_name(&stem, compact);
            let compiled = outcome.as_deref() == Some("compiled");
            if !compiled || !diagnostics.is_empty() || left != [library] {
                let outcome = outcome.unwrap_or_else(|| "refused".to_owned());
                wrong.push(format!(
                    "{name} compact={compact}: {outcome}, left {left:?}, diagnostics:\n{diagnostics}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "not compiled as before:\n{}", wrong.join("\n"));
    Ok(())
}

/// The calls of [`const_noarg`] and the error of each
const NOARG_CALLS: [(&str, &str); 3] = [
    ("$port_connected()", "invalid argument count: expected 1 arguments but found 0"),
    ("$simparam()", "invalid argument count: expected at least 1 arguments but found 0"),
    ("$simparam$str()", "invalid argument count: expected 1 arguments but found 0"),
];

const NOARG_FUNCTION: &str =
    "analog function real f1;\n        input x;\n        real x;\n        f1 = x * E;\n    endfunction\n    ";

/// The places of a call of [`NOARG_CALLS`] that gives a number, which stands for `E`: the
/// declarations, a statement of the analog block, and whether [`NOARG_FUNCTION`] stands
/// above them: a parameter of the model and of the instance, an integer, a local
/// parameter, a bound, an excluded value, the initial value of a variable, the analog
/// block, and a function that the analog block, a parameter and a variable call
const NOARG_PLACES: [(&str, &str, bool); 11] = [
    ("parameter real pp = E;", "I(a, b) <+ pp * V(a, b);", false),
    ("(* type = \"instance\" *) parameter real pp = E;", "I(a, b) <+ pp * V(a, b);", false),
    ("parameter integer pp = E;", "I(a, b) <+ pp * V(a, b);", false),
    ("localparam real pp = E;", "I(a, b) <+ pp * V(a, b);", false),
    ("parameter real pp = 1.0 from [E:inf);", "I(a, b) <+ pp * V(a, b);", false),
    ("parameter real pp = 1.0 exclude E;", "I(a, b) <+ pp * V(a, b);", false),
    ("real pp = E;", "I(a, b) <+ pp * V(a, b);", false),
    ("parameter real pp = 1.0;", "I(a, b) <+ pp * E * V(a, b);", false),
    ("parameter real pp = 1.0;", "I(a, b) <+ pp * f1(1.0) * V(a, b);", true),
    ("parameter real pp = f1(1.0);", "I(a, b) <+ pp * V(a, b);", true),
    ("real pp = f1(1.0);", "I(a, b) <+ pp * V(a, b);", true),
];

/// The places of `$simparam$str()`, which gives a string
const NOARG_STRING_PLACES: [(&str, &str, bool); 4] = [
    ("parameter string pp = E;", "if (pp == \"x\") I(a, b) <+ V(a, b);", false),
    ("localparam string pp = E;", "if (pp == \"x\") I(a, b) <+ V(a, b);", false),
    ("string pp = E;", "if (pp == \"x\") I(a, b) <+ V(a, b);", false),
    ("parameter real pp = 1.0;", "if (E == \"x\") I(a, b) <+ pp * V(a, b);", false),
];

/// `$port_connected()`, `$simparam()` and `$simparam$str()`, written without an argument,
/// are refused as any source that is not Verilog-A is, with `-s` and without, in every
/// place of [`NOARG_PLACES`] and [`NOARG_STRING_PLACES`]: with the error of the argument
/// count at the call and no other message, without a panic and without a file beside the
/// source. (The compiler of record, commit e2c111d3, ended with a panic for
/// `$port_connected()` in every place and for the other two in a parameter and in the
/// initial value of a variable.)
pub fn const_noarg() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong: Vec<String> = Vec::new();
    let mut count = 0;
    for compact in [true, false] {
        for (n, (call, message)) in NOARG_CALLS.iter().enumerate() {
            let places: &[_] =
                if *call == "$simparam$str()" { &NOARG_STRING_PLACES } else { &NOARG_PLACES };
            for (m, (decl, stmt, function)) in places.iter().enumerate() {
                let function = if *function { NOARG_FUNCTION } else { "" };
                let src = format!(
                    "`include \"disciplines.vams\"\nmodule m(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    {function}{decl}\n    analog begin\n        {stmt}\n        I(c, b) <+ V(c, b);\n    end\nendmodule\n"
                )
                .replace('E', call);
                let stem = format!("openvaf_param_const_noarg_{n}_{m}_{compact}");
                let (mut outcome, diagnostics, left) = outcome_of(&dir, &stem, &src, compact)?;
                if outcome.is_none() {
                    let (line, column) = place_of(&src, call);
                    let place = format!("/{stem}.va:{line}:{column}");
                    outcome = not_the_one_error(&diagnostics, message, &place, &[]);
                }
                if !left.is_empty() {
                    let outcome = outcome.get_or_insert_with(|| "refused".to_owned());
                    outcome.push_str(&format!(", left {}", left.join(" ")));
                }
                count += 1;
                if let Some(outcome) = outcome {
                    let mode = if compact { "" } else { " (-s)" };
                    wrong.push(format!("`{call}` in `{decl}` / `{stmt}`{mode}: {outcome}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} sources are not refused with the one error:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    Ok(())
}

/// A read of an array parameter in the value of the parameter itself, which stands for `E`
/// in a place of [`CONST_REFUSED_PLACES`]: the expression, and the parameter that each of
/// its errors names, in the order of the text (the n-th error is at the n-th `q2`). An
/// element, two of them, the array as a whole, an assignment pattern of its elements, an
/// index that is an expression (the first element is named), in an arm of `?:` and in the
/// argument of a function of the language.
const ARRAY_READS: [(&str, &[&str]); 8] = [
    ("q2[1]", &["q2[1]"]),
    ("q2[0] + q2[1]", &["q2[0]", "q2[1]"]),
    ("fsum(q2)", &["q2"]),
    ("fsum('{q2[1], q2[0]})", &["q2[1]", "q2[0]"]),
    ("q2[k]", &["q2[0]"]),
    ("q2[1 - k]", &["q2[0]"]),
    ("((q > 0) ? 1.0 : q2[1])", &["q2[1]"]),
    ("exp(q2[1])", &["q2[1]"]),
];

/// A parameter whose default value or range, and a local parameter whose value, reads an
/// array parameter that is declared after it ([`ARRAY_READS`]) is refused as any source
/// that is not Verilog-A is, with `-s` and without, in every place of
/// [`CONST_REFUSED_PLACES`]: with the error "definition of 'pp' references parameter
/// 'q2[1]' defined afterwards" at each read, as a scalar parameter that is declared
/// afterwards has it, without a panic and without a file beside the source. A whole array
/// is named by its name. (The compiler of record, commit e2c111d3, ended with a panic for
/// each.) The range of an array parameter is that of each of its elements: one error for
/// each, with a later array as with a later scalar parameter.
pub fn const_array_refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    // the sources that are not refused with their errors: what happened instead
    let mut wrong: Vec<(String, String)> = Vec::new();
    let mut count = 0;
    let later = |pp: &str, name: &str| {
        format!("definition of '{pp}' references parameter '{name}' defined afterwards")
    };
    for compact in [true, false] {
        let mode = if compact { "" } else { " (-s)" };
        for (n, (read, names)) in ARRAY_READS.iter().enumerate() {
            for (m, &(decl, used)) in CONST_REFUSED_PLACES.iter().enumerate() {
                let decl = decl.replace('E', read);
                let src = format!(
                    "`include \"disciplines.vams\"\nmodule m(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    parameter real q = 3.0;\n    parameter integer k = 1;\n{FSUM}    {decl}\n{LATER_ARRAY}    analog begin\n        I(a, b) <+ {used} * V(a, b);\n        I(c, b) <+ V(c, b);\n    end\nendmodule\n"
                );
                let stem = format!("openvaf_param_const_array_refused_{n}_{m}_{compact}");
                let (mut outcome, diagnostics, left) = outcome_of(&dir, &stem, &src, compact)?;
                if outcome.is_none() {
                    let pp = if decl.contains("pp[0:1]") { "pp[0]" } else { "pp" };
                    // the reads are the first names `q2` of the source
                    let mut from = 0;
                    let expected: Vec<_> = names
                        .iter()
                        .map(|name| {
                            let at = from + src[from..].find("q2").expect("a read of q2");
                            from = at + 2;
                            let (line, column) = place_at(&src, at);
                            (later(pp, *name), format!("/{stem}.va:{line}:{column}"))
                        })
                        .collect();
                    outcome = not_these_errors(&diagnostics, &expected);
                }
                if !left.is_empty() {
                    let outcome = outcome.get_or_insert_with(|| "refused".to_owned());
                    outcome.push_str(&format!(", left {}", left.join(" ")));
                }
                count += 1;
                if let Some(outcome) = outcome {
                    wrong.push((format!("`{decl}`{mode}"), outcome));
                }
            }
        }

        // the range of an array: an error for each element, for a later scalar parameter
        // (as before) and for an element of a later array
        for (n, (read, after)) in [("q2", "    parameter real q2 = 4.0;\n"), ("q2[0]", LATER_ARRAY)]
            .into_iter()
            .enumerate()
        {
            let decl = format!("parameter real pp[0:2] = '{{1.0, 2.0, 3.0}} from [{read}:inf);");
            let src = format!(
                "`include \"disciplines.vams\"\nmodule m(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    {decl}\n{after}    analog begin\n        I(a, b) <+ pp[0] * V(a, b);\n        I(c, b) <+ V(c, b);\n    end\nendmodule\n"
            );
            let stem = format!("openvaf_param_const_array_refused_range_{n}_{compact}");
            let (mut outcome, diagnostics, left) = outcome_of(&dir, &stem, &src, compact)?;
            if outcome.is_none() {
                let (line, column) = place_of(&src, "q2");
                let place = format!("/{stem}.va:{line}:{column}");
                let expected: Vec<_> = ["pp[0]", "pp[1]", "pp[2]"]
                    .into_iter()
                    .map(|pp| (later(pp, read), place.clone()))
                    .collect();
                outcome = not_these_errors(&diagnostics, &expected);
            }
            if !left.is_empty() {
                let outcome = outcome.get_or_insert_with(|| "refused".to_owned());
                outcome.push_str(&format!(", left {}", left.join(" ")));
            }
            count += 1;
            if let Some(outcome) = outcome {
                wrong.push((format!("`{decl}`{mode}"), outcome));
            }
        }
    }
    // how often each outcome was seen, and the first sources of the list
    let mut outcomes: Vec<(&str, usize)> = Vec::new();
    for (_, outcome) in &wrong {
        let kind = outcome.split(", left").next().unwrap_or(outcome);
        let kind = if kind.starts_with("reported") { "refused with other errors" } else { kind };
        match outcomes.iter_mut().find(|(seen, _)| *seen == kind) {
            Some((_, times)) => *times += 1,
            None => outcomes.push((kind, 1)),
        }
    }
    let list: Vec<_> =
        wrong.iter().take(30).map(|(what, outcome)| format!("{what}: {outcome}")).collect();
    assert!(
        wrong.is_empty(),
        "{} of {count} sources are not refused with their errors:\n{outcomes:#?}\nthe first of them:\n{}",
        wrong.len(),
        list.join("\n")
    );
    Ok(())
}

/// The functions of the module of [`const_array_accepted`], above the 40 functions
/// `f1 = x * fsum(arr);`, `f2 = f1(x) + 1.0;` and so on
const ARRAY_FUNCTIONS: &str = r#"`include "disciplines.vams"
module pca(a, b);
    inout a, b;
    electrical a, b;
    parameter real q = 3.0;
    parameter integer k = 1;
    analog function real fsum;
        input v;
        real v[0:1];
        fsum = v[0] + v[1];
    endfunction
    analog function real fweigh;
        input v;
        real v[0:1];
        fweigh = v[0] + 10.0 * v[1];
    endfunction
    analog function real fassign;
        input x;
        real x;
        real t[0:1];
        begin
            t = arr;
            fassign = x * t[1];
        end
    endfunction
    analog function real farg;
        input x;
        real x;
        farg = x * fweigh(arr);
    endfunction
    analog function real flate;
        input x;
        real x;
        flate = x * fweigh(late);
    endfunction
"#;

/// The declarations of the module of [`const_array_accepted`]: an array parameter and the
/// parameters below it that read it, in the parameter itself (`d_`) and through a function
/// (`w_`), and variables whose initial value reads an array that is declared below them
const ARRAY_DECLS: &str = r#"    parameter real arr[0:1] = '{1.0, 2.0};
    parameter real d_elem = arr[1];
    (* type = "instance" *) parameter real d_inst = arr[1];
    parameter integer d_int = arr[1];
    parameter real d_arr[0:1] = '{arr[1], 1.0};
    parameter real d_lower = 1.5 from [arr[0]:inf);
    parameter real d_value = 1.5 exclude arr[1];
    localparam real d_local = arr[1];
    parameter real d_whole = fweigh(arr);
    parameter real d_pattern = fweigh('{arr[1], arr[0]});
    parameter real d_index = arr[k];
    parameter real d_index_expr = arr[1 - k];
    parameter real d_cond = (q > 0) ? arr[1] : arr[0];
    parameter real w_assign = fassign(1.0);
    parameter real w_sum = f1(1.0);
    parameter real w_arg = farg(1.0);
    (* type = "instance" *) parameter real w_inst = farg(2.0);
    parameter integer w_int = farg(1.0);
    parameter real w_arr[0:1] = '{farg(1.0), 1.0};
    parameter real w_lower = 100.0 from [farg(1.0):inf);
    parameter real w_value = 1.5 exclude fassign(1.0);
    localparam real w_local = fassign(3.0);
    parameter real w_chain2 = f2(1.0);
    parameter real w_chain40 = f40(1.0);
    real x_elem = late[1];
    real x_whole = fweigh(late);
    real x_fun = flate(1.0);
    parameter real late[0:1] = '{3.0, 4.0};
"#;

/// What an instance of the module of [`const_array_accepted`] reads: the name of the
/// output variable `o_<name>` that holds a value, and the value
const ARRAY_VALUES: [(&str, &str); 28] = [
    ("d_elem", "d_elem"),
    ("d_inst", "d_inst"),
    ("d_int", "d_int"),
    ("d_arr0", "d_arr[0]"),
    ("d_arr1", "d_arr[1]"),
    ("d_lower", "d_lower"),
    ("d_value", "d_value"),
    ("d_local", "d_local"),
    ("d_whole", "d_whole"),
    ("d_pattern", "d_pattern"),
    ("d_index", "d_index"),
    ("d_index_expr", "d_index_expr"),
    ("d_cond", "d_cond"),
    ("w_assign", "w_assign"),
    ("w_sum", "w_sum"),
    ("w_arg", "w_arg"),
    ("w_inst", "w_inst"),
    ("w_int", "w_int"),
    ("w_arr0", "w_arr[0]"),
    ("w_arr1", "w_arr[1]"),
    ("w_lower", "w_lower"),
    ("w_value", "w_value"),
    ("w_local", "w_local"),
    ("w_chain2", "w_chain2"),
    ("w_chain40", "w_chain40"),
    ("x_elem", "x_elem"),
    ("x_whole", "x_whole"),
    ("x_fun", "x_fun"),
];

fn array_source() -> String {
    let mut src = String::from(ARRAY_FUNCTIONS);
    src += &function_chain(40, "f1 = x * fsum(arr);");
    src += ARRAY_DECLS;
    for (name, _) in ARRAY_VALUES {
        src += &format!("    (* desc = \"{name}\" *) real o_{name};\n");
    }
    src += "    analog begin\n";
    for (name, read) in ARRAY_VALUES {
        src += &format!("        o_{name} = {read};\n");
    }
    src + "        I(a, b) <+ q * V(a, b);\n    end\nendmodule\n"
}

/// What is given on the line of the model of [`const_array_accepted`]
#[derive(Clone, Copy, Default)]
struct ArraySet {
    arr: Option<[f64; 2]>,
    q: Option<f64>,
    k: Option<i32>,
}

impl ArraySet {
    /// The value that `name` of [`ARRAY_VALUES`] has for an instance of the model
    fn value(&self, name: &str) -> f64 {
        let [first, second] = self.arr.unwrap_or([1.0, 2.0]);
        let (q, k) = (self.q.unwrap_or(3.0), self.k.unwrap_or(1));
        match name {
            "d_elem" | "d_inst" | "d_int" | "d_arr0" | "d_local" | "w_assign" => second,
            "d_arr1" | "w_arr1" => 1.0,
            "d_lower" | "d_value" | "w_value" => 1.5,
            "w_lower" => 100.0,
            "d_whole" | "w_arg" | "w_arr0" => first + 10.0 * second,
            // the integer that is next to the value
            "w_int" => (first + 10.0 * second).round(),
            "d_pattern" => second + 10.0 * first,
            "d_index" if k == 1 => second,
            "d_index" => first,
            "d_index_expr" if k == 1 => first,
            "d_index_expr" => second,
            "d_cond" if q > 0.0 => second,
            "d_cond" => first,
            "w_sum" => first + second,
            "w_inst" => 2.0 * (first + 10.0 * second),
            "w_local" => 3.0 * second,
            // 1 from each of the functions above the first one
            "w_chain2" => first + second + 1.0,
            "w_chain40" => first + second + 39.0,
            "x_elem" => 4.0,
            "x_whole" | "x_fun" => 43.0,
            _ => unreachable!("{name}"),
        }
    }
}

/// An array parameter that is declared before the parameters that read it: an element, the
/// array as a whole, an assignment pattern of its elements and an element that an index
/// selects, in the default value of a parameter of the model and of the instance, of an
/// integer and of an array, in a bound, as a value that is excluded and in a local
/// parameter, read in the parameter itself and through 1, 2 and 40 analog functions; and
/// the initial value of a variable, which reads an array that is declared below it. The
/// values are those of the array as the model has it (the default `'{1.0, 2.0}` and
/// `'{0.25, 8.0}` on the model line), with `-s` and without: what
/// [`const_array_refused`] and [`const_function_refused`] refuse for an array that is
/// declared afterwards works as before with one that is declared before.
pub fn const_array_accepted() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let base = ArraySet::default();
    let given = ArraySet { arr: Some([0.25, 8.0]), ..base };
    let sets = [
        base,
        given,
        ArraySet { q: Some(-1.0), ..base },
        ArraySet { k: Some(0), ..base },
        ArraySet { q: Some(-1.0), k: Some(0), ..given },
    ];

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_param_const_array_accepted_{compact}.va"));
        std::fs::write(&root_file, array_source())?;
        let desc = module(compile_and_load_modules(&root_file, compact), "pca");

        // a model with `set` and `given` on its line, and an instance of it, evaluated once
        let instance_of = |set: &ArraySet, given: &[(&str, f64)]| {
            let model = desc.new_model();
            if let Some(arr) = set.arr {
                model.set_real_array_param(desc.param_id("arr"), &arr);
            }
            if let Some(q) = set.q {
                model.set_real_param(desc.param_id("q"), q);
            }
            if let Some(k) = set.k {
                model.set_int_param(desc.param_id("k"), k);
            }
            for &(name, val) in given {
                model.set_real_param(desc.param_id(name), val);
            }
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 1.0);
            sim.set_voltage("b", 0.0);
            instance.eval(&model, &mut sim, OP);
            Ok::<_, anyhow::Error>((model, instance))
        };

        for (n, set) in sets.iter().enumerate() {
            let (model, instance) = instance_of(set, &[])?;
            for (name, _) in ARRAY_VALUES {
                let val = instance.real_opvar(&model, desc.opvar_id(&format!("o_{name}")));
                let exp = set.value(name);
                assert_eq!(val, exp, "compact={compact} set {n}: {name}");
            }
        }
        // the numbers of the default array '{1.0, 2.0}
        let (model, instance) = instance_of(&base, &[])?;
        for (name, expected) in [
            ("d_elem", 2.0),
            ("d_whole", 21.0),
            ("d_pattern", 12.0),
            ("w_assign", 2.0),
            ("w_sum", 3.0),
            ("w_arg", 21.0),
            ("w_inst", 42.0),
            ("w_int", 21.0),
            ("w_local", 6.0),
            ("w_chain2", 4.0),
            ("w_chain40", 42.0),
        ] {
            let val = instance.real_opvar(&model, desc.opvar_id(&format!("o_{name}")));
            assert_eq!(val, expected, "compact={compact}: {name}");
        }

        // The ranges: d_lower from [arr[0]:inf), d_value exclude arr[1], w_lower from
        // [arr[0] + 10 * arr[1]:inf) and w_value exclude arr[1].
        let refused = |set: &ArraySet, name: &str, val: f64| {
            let Err(err) = instance_of(set, &[(name, val)]) else { return false };
            let expected = format!("value supplied for parameter '{name}' is out of bounds");
            assert_eq!(format!("{err}"), expected, "compact={compact} {name}={val:e}");
            true
        };
        for (set, name, val, expected) in [
            (base, "d_lower", 0.5, true),
            (base, "d_lower", 1.0, false),
            (base, "d_value", 2.0, true),
            (base, "d_value", 2.5, false),
            (base, "w_lower", 20.5, true),
            (base, "w_lower", 21.0, false),
            (base, "w_value", 2.0, true),
            (base, "w_value", 8.0, false),
            (given, "d_lower", 0.2, true),
            (given, "d_lower", 0.5, false),
            (given, "d_value", 8.0, true),
            (given, "d_value", 2.0, false),
            (given, "w_lower", 80.0, true),
            (given, "w_lower", 80.25, false),
            (given, "w_value", 8.0, true),
            (given, "w_value", 2.0, false),
        ] {
            assert_eq!(
                refused(&set, name, val),
                expected,
                "compact={compact} arr given={}: {name}={val:e} is refused",
                set.arr.is_some()
            );
        }
    }
    Ok(())
}

/// The functions of the module `pf` of [`follows_function`], above the 40 functions
/// `f1 = x * qi;`, `f2 = f1(x) + 1.0;` and so on: `fe`, `fe2`, `fg`, `fel` and `fwh` read
/// a parameter of the instance, `farea` one of the model that follows the instance, `fm`
/// one of the model
const FOLLOW_FUNCTIONS: &str = r#"`include "disciplines.vams"
module pf(a, b);
    inout a, b;
    electrical a, b;
    analog function real fe;
        input x;
        real x;
        fe = x * qi;
    endfunction
    analog function real fe2;
        input x;
        real x;
        fe2 = 1.0 + fe(x);
    endfunction
    analog function real fg;
        input x;
        real x;
        fg = $param_given(qi) ? x : 2.0 * x;
    endfunction
    analog function real farea;
        input x;
        real x;
        farea = x * area;
    endfunction
    analog function real fm;
        input x;
        real x;
        fm = x * g;
    endfunction
    analog function real fweigh;
        input v;
        real v[0:1];
        fweigh = v[0] + 10.0 * v[1];
    endfunction
    analog function real fel;
        input x;
        real x;
        fel = x * ai[1];
    endfunction
    analog function real fwh;
        input x;
        real x;
        fwh = x * fweigh(ai);
    endfunction
"#;

/// The declarations of the module `pf` of [`follows_function`]: pairs of parameters of the
/// model, `d_<case>` with a read written in the parameter itself and `f_<case>` with the
/// same read in an analog function that the parameter calls. And the modules `pfr_d` and
/// `pfr_f`, in which a range makes the read.
const FOLLOW_DECLS: &str = r#"    (* type = "instance" *) parameter real qi = 2.0;
    (* type = "instance" *) parameter real ai[0:1] = '{1.0, 2.0};
    parameter real g = 0.5;
    parameter real area = 3.0 * qi;
    parameter real d_mul = 3.0 * qi;
    parameter real f_mul = fe(3.0);
    parameter real d_given = $param_given(qi) ? 1.0 : 2.0;
    parameter real f_given = fg(1.0);
    localparam real half_d = 0.5 * qi;
    parameter real d_local = half_d * 2.0;
    localparam real half_f = fe(0.5);
    parameter real f_local = half_f * 2.0;
    parameter real d_two = 1.0 + 3.0 * qi;
    parameter real f_two = fe2(3.0);
    parameter real d_arr[0:1] = '{3.0 * qi, 1.0};
    parameter real f_arr[0:1] = '{fe(3.0), 1.0};
    parameter real d_area = 1.0 * area;
    parameter real f_area = farea(1.0);
    (* type = "instance" *) parameter real d_inst = 1.0 * area;
    (* type = "instance" *) parameter real f_inst = farea(1.0);
    parameter real d_chain = 3.0 * qi + 39.0;
    parameter real f_chain = f40(3.0);
    parameter real d_elem = 3.0 * ai[1];
    parameter real f_elem = fel(3.0);
    parameter real d_whole = 3.0 * fweigh(ai);
    parameter real f_whole = fwh(3.0);
    parameter integer d_int = 3.0 * qi;
    parameter integer f_int = fe(3.0);
    parameter real d_model = 3.0 * g;
    parameter real f_model = fm(3.0);
"#;

const FOLLOW_RANGE: &str = r#"
module pfr_d(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real qi = 2.0;
    parameter real lim = 0.5 from [0:qi);
    parameter real ex = 7.5 exclude 3.0 * qi;
    analog I(a, b) <+ (lim + ex) * V(a, b);
endmodule

module pfr_f(a, b);
    inout a, b;
    electrical a, b;
    analog function real fe;
        input x;
        real x;
        fe = x * qi;
    endfunction
    (* type = "instance" *) parameter real qi = 2.0;
    parameter real lim = 0.5 from [0:fe(1.0));
    parameter real ex = 7.5 exclude fe(3.0);
    analog I(a, b) <+ (lim + ex) * V(a, b);
endmodule
"#;

/// The cases of [`FOLLOW_DECLS`] whose parameters are real and follow the instance
const FOLLOW_CASES: [&str; 10] =
    ["mul", "given", "local", "two", "arr", "area", "inst", "chain", "elem", "whole"];

fn follow_source() -> String {
    let mut src = String::from(FOLLOW_FUNCTIONS);
    src += &function_chain(40, "f1 = x * qi;");
    src += FOLLOW_DECLS;
    let names: Vec<String> = FOLLOW_CASES
        .iter()
        .chain(&["model"])
        .flat_map(|case| [format!("d_{case}"), format!("f_{case}")])
        .collect();
    for name in &names {
        src += &format!("    (* desc = \"{name}\" *) real o_{name};\n");
    }
    src += "    (* desc = \"d_int\" *) integer o_d_int;\n    (* desc = \"f_int\" *) integer o_f_int;\n";
    src += "    analog begin\n";
    for name in &names {
        let index = if name.ends_with("_arr") { "[0]" } else { "" };
        src += &format!("        o_{name} = {name}{index};\n");
    }
    src += "        o_d_int = d_int;\n        o_f_int = f_int;\n";
    src + "        I(a, b) <+ g * V(a, b);\n    end\nendmodule\n" + FOLLOW_RANGE
}

/// What a netlist gives an instance of `pf`: `qi` on the line of the model and on that of
/// the instance, and the array `ai` on the line of the instance
#[derive(Clone, Copy, Default)]
struct FollowSet {
    model_qi: Option<f64>,
    qi: Option<f64>,
    ai: Option<[f64; 2]>,
}

impl FollowSet {
    /// `qi` as the instance has it
    fn qi(&self) -> f64 {
        self.qi.or(self.model_qi).unwrap_or(2.0)
    }

    /// The value that the parameters `d_<case>` and `f_<case>` have for the instance
    fn value(&self, case: &str) -> f64 {
        let [first, second] = self.ai.unwrap_or([1.0, 2.0]);
        match case {
            "mul" | "arr" | "area" | "inst" => 3.0 * self.qi(),
            // given for the instance: on its line or on the line of its model
            "given" if self.qi.or(self.model_qi).is_some() => 1.0,
            "given" => 2.0,
            "local" => self.qi(),
            "two" => 1.0 + 3.0 * self.qi(),
            "chain" => 3.0 * self.qi() + 39.0,
            "elem" => 3.0 * second,
            "whole" => 3.0 * (first + 10.0 * second),
            // 3 * g, with g of the model
            "model" => 1.5,
            _ => unreachable!("{case}"),
        }
    }
}

/// "Since gate_cap depends on the value of gate_width and gate_length, a modification of
/// gate_width or gate_length changes the value of gate_cap." (Verilog-AMS 2023, 6.3.4) A
/// parameter of the model whose default value or range calls an analog function that
/// reads a parameter of the instance, itself or through the functions it calls, follows
/// the instance exactly as the parameter with the same read written in it does
/// ([`follows`]): each `f_<case>` beside its `d_<case>`, for instances of one model with
/// `qi` of 5, of 0.25 and without one, and with `qi` on the line of the model, with `-s`
/// and without. The read is a parameter of the instance, `$param_given` of one, a local
/// parameter that calls the function, through 2 and through 40 functions, in an element of
/// an array parameter, a parameter of the model that itself follows, an element and the
/// whole of an array parameter of the instance, and in an integer. A function that reads
/// parameters of the model only does not make the parameter follow. A range that calls
/// such a function is that of the instance. (Before, the value of such a parameter was
/// worked out once for the model: `f_mul` was 6 for an instance with `qi = 5`.)
///
/// An analog function has no hierarchical system parameter to read: `$mfactor` and the
/// other five are not found in it, as before. And a function that calls itself is its own
/// error: the reads of the functions are collected once each.
pub fn follows_function() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [true, false] {
        let root_file = dir.join(format!("openvaf_param_dependence_follows_function_{compact}.va"));
        std::fs::write(&root_file, follow_source())?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "pf");

        // for the simulator each is a parameter of the model, as its declaration says
        for param in desc.params() {
            let name = unsafe { osdi_str(*param.name) };
            let instance = ["$mfactor", "qi", "ai", "d_inst", "f_inst"].contains(&name);
            let kind = if instance { PARA_KIND_INST } else { PARA_KIND_MODEL };
            assert_eq!(param.flags & PARA_KIND_MASK, kind, "compact={compact}: {name}");
        }

        // an instance of `model` under `set`, set up and evaluated once
        let instance_of = |model: &OsdiModel, set: &FollowSet| {
            let mut instance = model.new_instance();
            if let Some(qi) = set.qi {
                instance.set_real_param(desc.param_id("qi"), qi);
            }
            if let Some(ai) = set.ai {
                instance.set_real_array_param(desc.param_id("ai"), &ai);
            }
            let mut sim = instance.mock_simulation(model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 1.0);
            sim.set_voltage("b", 0.0);
            instance.eval(model, &mut sim, OP);
            Ok::<_, anyhow::Error>(instance)
        };
        // the parameters of `instance` are those of `set`
        let check = |what: &str, model: &OsdiModel, instance: &OsdiInstance, set: &FollowSet| {
            for case in FOLLOW_CASES {
                let expected = set.value(case);
                for param in [format!("d_{case}"), format!("f_{case}")] {
                    // the value first: what the evaluation of the instance read
                    let read = instance.real_opvar(model, desc.opvar_id(&format!("o_{param}")));
                    assert_eq!(read, expected, "{what}: {param}");
                    assert_real(what, instance, model, &param, expected);
                }
            }
            let expected = (3.0 * set.qi()).round() as i32;
            for param in ["d_int", "f_int"] {
                let read = instance.int_opvar(model, desc.opvar_id(&format!("o_{param}")));
                assert_eq!(read, expected, "{what}: {param}");
                assert_int(what, instance, model, param, expected);
            }
            // of the model: one value, and none of the instance
            for param in ["d_model", "f_model"] {
                let read = instance.real_opvar(model, desc.opvar_id(&format!("o_{param}")));
                assert_eq!(read, set.value("model"), "{what}: {param}");
                assert_eq!(
                    instance.real_param(model, desc.param_id(param)),
                    None,
                    "{what}: {param}"
                );
            }
        };

        // three instances of one model: each has its own values
        let model = model_with(desc, &[])?;
        let sets = [
            FollowSet { qi: Some(5.0), ..Default::default() },
            FollowSet { qi: Some(0.25), ai: Some([3.0, 4.0]), ..Default::default() },
            FollowSet::default(),
        ];
        let instances = sets
            .iter()
            .map(|set| instance_of(&model, set))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (n, (set, instance)) in sets.iter().zip(&instances).enumerate() {
            check(&format!("compact={compact}, instance {n} of one model"), &model, instance, set);
        }
        // the numbers of the instance with qi = 5, and of the one without
        for (instance, mul, two, chain, whole) in
            [(&instances[0], 15.0, 16.0, 54.0, 63.0), (&instances[2], 6.0, 7.0, 45.0, 63.0)]
        {
            let read =
                |name: &str| instance.real_opvar(&model, desc.opvar_id(&format!("o_{name}")));
            assert_eq!(
                [read("f_mul"), read("f_two"), read("f_chain"), read("f_whole")],
                [mul, two, chain, whole],
                "compact={compact}"
            );
        }
        // the model has what its own qi gives
        assert_eq!(model.real_param(desc.param_id("f_mul")), 6.0, "compact={compact}");

        // qi on the line of the model: an instance without one has that
        let model = model_with(desc, &[("qi", Real(4.0))])?;
        for (n, qi) in [None, Some(7.0)].into_iter().enumerate() {
            let set = FollowSet { model_qi: Some(4.0), qi, ai: None };
            let instance = instance_of(&model, &set)?;
            check(
                &format!("compact={compact}, qi=4 on the model, instance {n}"),
                &model,
                &instance,
                &set,
            );
        }

        // such a parameter given on the line of the model: that value, for every instance
        let model = model_with(desc, &[("f_mul", Real(100.0)), ("d_mul", Real(100.0))])?;
        let instance = instance_of(&model, &FollowSet { qi: Some(5.0), ..Default::default() })?;
        for param in ["d_mul", "f_mul"] {
            assert_real(&format!("compact={compact}, given"), &instance, &model, param, 100.0);
        }

        // The ranges of pfr_d and pfr_f, lim = 0.5 from [0:qi) and ex = 7.5 exclude 3 * qi:
        // those of the instance. The name of the parameter that an instance is refused for.
        for name in ["pfr_d", "pfr_f"] {
            let desc = module(libs, name);
            let refused = |lim: Option<f64>, qi: Option<f64>| -> Result<Option<&'static str>> {
                let given: Vec<_> = lim.iter().map(|&lim| ("lim", Real(lim))).collect();
                let model = model_with(desc, &given)?;
                let given: Vec<_> = qi.iter().map(|&qi| ("qi", Real(qi))).collect();
                let Err(err) = instance_with(&model, &given) else { return Ok(None) };
                let msg = format!("{err:?}");
                let param = ["lim", "ex"].into_iter().find(|param| {
                    msg.contains(&format!(
                        "value supplied for parameter '{param}' is out of bounds"
                    ))
                });
                Ok(Some(param.unwrap_or_else(|| panic!("{name} compact={compact}: {msg}"))))
            };
            for (lim, qi, expected) in [
                (None, None, None),
                (None, Some(4.0), None),
                (None, Some(0.25), Some("lim")),
                (None, Some(0.5), Some("lim")),
                (None, Some(2.5), Some("ex")),
                (Some(2.5), Some(3.0), None),
                (Some(2.5), None, Some("lim")),
                (Some(2.5), Some(2.5), Some("lim")),
            ] {
                assert_eq!(
                    refused(lim, qi)?,
                    expected,
                    "{name} compact={compact}: lim={lim:?} on the model, qi={qi:?} on the instance"
                );
            }
        }

        // an analog function has no hierarchical system parameter to read
        for (n, name) in ["$mfactor", "$xposition", "$yposition", "$angle", "$hflip", "$vflip"]
            .iter()
            .enumerate()
        {
            let src = format!(
                "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n    analog function real fe;\n        input x;\n        real x;\n        fe = x + {name};\n    endfunction\n    parameter real pp = fe(3.0);\n    analog I(a, b) <+ pp * V(a, b);\nendmodule\n"
            );
            let stem = format!("openvaf_param_dependence_follows_function_sys_{n}_{compact}");
            let (outcome, diagnostics, left) = outcome_of(&dir, &stem, &src, compact)?;
            let (line, column) = place_of(&src, name);
            let message = format!("'{name}' was not found in the current scope");
            let place = format!("/{stem}.va:{line}:{column}");
            let wrong = not_the_one_error(&diagnostics, &message, &place, &[]);
            assert_eq!(
                (outcome, wrong, left),
                (None, None, Vec::new()),
                "{name} compact={compact}"
            );
        }

        // functions that call each other and read a parameter of the instance: their error,
        // one for each, and nothing else
        let src = "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n    analog function real ring;\n        input x;\n        real x;\n        ring = gnir(x) + qi;\n    endfunction\n    analog function real gnir;\n        input x;\n        real x;\n        gnir = ring(x) * qi;\n    endfunction\n    (* type = \"instance\" *) parameter real qi = 2.0;\n    parameter real pp = ring(3.0);\n    analog I(a, b) <+ pp * V(a, b);\nendmodule\n";
        let stem = format!("openvaf_param_dependence_follows_function_ring_{compact}");
        let (outcome, diagnostics, left) = outcome_of(&dir, &stem, src, compact)?;
        let errors: Vec<_> =
            errors_of(&diagnostics).into_iter().map(|(message, _, _)| message).collect();
        let expected =
            ["the analog function 'ring' calls itself", "the analog function 'gnir' calls itself"];
        assert_eq!((outcome, left), (None, Vec::new()), "compact={compact}: functions in a ring");
        assert_eq!(errors, expected, "compact={compact}: functions in a ring");
    }
    Ok(())
}

/// The sources of [`const_function_reported_at`]: the reads of [`CONST_REPORTED_AT`] made
/// by an analog function that the value calls (an analysis function, an array that is
/// declared afterwards), and an element of such an array in a value of an instantiation
const CONST_FUNCTION_REPORTED_AT: [ReportedAt; 7] = [
    // a call in the module of an instance: an array that is declared afterwards
    ReportedAt {
        name: "module_array",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    analog function real fsum; input v; real v[0:1]; fsum = v[0] + v[1]; endfunction
    analog function real farg; input x; real x; farg = x * fsum(arr); endfunction
    parameter real g = farg(1.0);
    parameter real arr[0:1] = '{1.0, 2.0};
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    parameter real pp = 1.0;
    leaf x1(a, b);
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[(
            "definition of 'g' references parameter 'arr' defined afterwards",
            "parameter real g = farg(1.0);",
            Some((7, 24)),
        )],
    },
    // a noise function, in a parameter and in a variable of the module of an instance
    ReportedAt {
        name: "module_noise",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    analog function real fwn; input x; real x; fwn = x + white_noise(1.0, "n"); endfunction
    parameter real g = fwn(1.0);
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    parameter real pp = 1.0;
    leaf x1(a, b);
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[(
            "analysis function 'white_noise' is not allowed in constants",
            "parameter real g = fwn(1.0);",
            Some((6, 24)),
        )],
    },
    ReportedAt {
        name: "module_variable",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    analog function real ffn; input x; real x; ffn = x + flicker_noise(1.0, 1.0, "n"); endfunction
    real g = ffn(1.0);
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    parameter real pp = 1.0;
    leaf x1(a, b);
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[(
            "analysis function 'flicker_noise' is not allowed in constants",
            "real g = ffn(1.0);",
            Some((6, 14)),
        )],
    },
    // a value in an instantiation
    ReportedAt {
        name: "value_noise",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    analog function real fwn; input x; real x; fwn = x + white_noise(1.0, "n"); endfunction
    parameter real pp = 1.0;
    leaf #(.g(fwn(1.0))) x1(a, b);
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[(
            "analysis function 'white_noise' is not allowed in constants",
            "parameter real x1__g = fwn(1.0);",
            None,
        )],
    },
    // a value in the instantiation of an array of two instances: one call
    ReportedAt {
        name: "array_noise",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    analog function real fwn; input x; real x; fwn = x + white_noise(1.0, "n"); endfunction
    parameter real pp = 1.0;
    leaf #(.g(fwn(1.0))) x1[0:1] (a, b);
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[
            (
                "analysis function 'white_noise' is not allowed in constants",
                "parameter real x1_0__g = fwn(1.0);",
                None,
            ),
            (
                "analysis function 'white_noise' is not allowed in constants",
                "parameter real x1_1__g = fwn(1.0);",
                None,
            ),
        ],
    },
    // an array that is declared after the instantiation: through a function, and an element
    ReportedAt {
        name: "value_array",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    analog function real fsum; input v; real v[0:1]; fsum = v[0] + v[1]; endfunction
    analog function real farg; input x; real x; farg = x * fsum(arr); endfunction
    parameter real pp = 1.0;
    leaf #(.g(farg(1.0))) x1(a, b);
    parameter real arr[0:1] = '{1.0, 2.0};
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[(
            "definition of 'x1__g' references parameter 'arr' defined afterwards",
            "parameter real x1__g = farg(1.0);",
            None,
        )],
    },
    ReportedAt {
        name: "value_element",
        source: r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    analog I(p, n) <+ g * V(p, n);
endmodule
module m(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    parameter real pp = 1.0;
    leaf #(.g(arr[1])) x1(a, b);
    parameter real arr[0:1] = '{1.0, 2.0};
    analog begin I(a, b) <+ pp * V(a, b); I(c, b) <+ V(c, b); end
endmodule
"#,
        errors: &[(
            "definition of 'x1__g' references parameter 'arr[1]' defined afterwards",
            "parameter real x1__g = arr[1];",
            None,
        )],
    },
];

/// Where the errors of [`const_function_refused`] and [`const_array_refused`] are reported
/// if the call or the read is not written in the declaration of a parameter of the module
/// that is compiled, as [`const_reported_at`] has it for a read of `$temperature`: in the
/// module of an instance at the declaration there, for a parameter and for a variable, and
/// for a value in an instantiation in the text that the instantiations of the file are
/// flattened to, once for each instance of an array. Each source is refused, with `-s` and
/// without: the compiler does not panic and leaves no file beside the source.
pub fn const_function_reported_at() -> Result<()> {
    reported_at("openvaf_param_const_function_reported_at", &CONST_FUNCTION_REPORTED_AT)
}

/// The modules of [`const_function_variable`]. `pv_an`: an analog function with a variable
/// that only the analog block calls. `pv`: analog functions that have variables, above the
/// 40 functions `c1 = x * t;` with `real t = 2.0;` and `c<k> = t;` after
/// `t = t + c<k-1>(x);` with `real t = 1.0;`.
const VAR_FUNCTIONS: &str = r#"`include "disciplines.vams"
module pv_an(a, b);
    inout a, b;
    electrical a, b;
    analog function real fstep;
        input x;
        real x;
        real t = 2.0;
        begin
            t = t + 1.0;
            fstep = x * t;
        end
    endfunction
    (* desc = "an" *) real o_an;
    (* desc = "an2" *) real o_an2;
    analog begin
        o_an = fstep(1.0);
        o_an2 = fstep(1.0);
        I(a, b) <+ o_an2 * V(a, b);
    end
endmodule

module pv(a, b);
    inout a, b;
    electrical a, b;
    parameter real q = 3.0;
    (* type = "instance" *) parameter real qi = 2.0;
    // without an initial value: zero
    analog function real fnone;
        input x;
        real x;
        real t;
        fnone = x + t;
    endfunction
    analog function integer fnone_i;
        input n;
        integer n;
        integer k;
        fnone_i = n + k;
    endfunction
    // a number, a parameter, an expression, an integer
    analog function real fconst;
        input x;
        real x;
        real t = 2.0;
        fconst = x * t;
    endfunction
    analog function real fparam;
        input x;
        real x;
        real t = q;
        fparam = x * t;
    endfunction
    analog function real fexpr;
        input x;
        real x;
        real t = 2.0 * 3.0 + exp(0.0);
        fexpr = x * t;
    endfunction
    analog function real fint;
        input x;
        real x;
        integer n = 3;
        fint = x * n;
    endfunction
    // an array, with initial values and without
    analog function real farr;
        input x;
        real x;
        real v[0:1] = '{1.0, 2.0};
        farr = x * (v[0] + 10.0 * v[1]);
    endfunction
    analog function real farr0;
        input x;
        real x;
        real v[0:1];
        begin
            v[0] = x;
            farr0 = v[0] + v[1] + 1.0;
        end
    endfunction
    // two variables
    analog function real ftwo;
        input x;
        real x;
        real t = 2.0;
        real u = 5.0;
        ftwo = x * t + u;
    endfunction
    // assigned before it is read
    analog function real fset;
        input x;
        real x;
        real t = 2.0;
        begin
            t = 4.0 * x;
            fset = t + 1.0;
        end
    endfunction
    // read before it is assigned, with an initial value and without
    analog function real fstep;
        input x;
        real x;
        real t = 2.0;
        begin
            t = t + 1.0;
            fstep = x * t;
        end
    endfunction
    analog function real fcount;
        input x;
        real x;
        real c;
        begin
            c = c + 1.0;
            fcount = x + c;
        end
    endfunction
    // assigned on one path
    analog function real fpath;
        input x;
        real x;
        real t;
        begin
            if (x > 0.0)
                t = 3.0;
            fpath = x * t + 1.0;
        end
    endfunction
    // a string, a variable of a named block
    analog function real fstr;
        input x;
        real x;
        string s = "u";
        fstr = (s == "u") ? x : 2.0 * x;
    endfunction
    analog function real fblk;
        input x;
        real x;
        begin : blk
            real y = 2.0;
            fblk = x * y;
        end
    endfunction
    // an initial value that calls a function with a variable
    analog function real fcall;
        input x;
        real x;
        real t = fconst(4.0);
        fcall = x + t;
    endfunction
    // beside an argument that is an array, whose elements are variables of the function
    analog function real fwarr;
        input v;
        real v[0:1];
        real t = 2.0;
        begin
            t = t + v[0];
            fwarr = t + 10.0 * v[1];
        end
    endfunction
    // with an output argument, which a variable of the calling function takes
    analog function real fout;
        input x;
        output y;
        real x, y;
        real t = 2.0;
        begin
            t = t + 1.0;
            y = x * t;
            fout = y + 1.0;
        end
    endfunction
    analog function real fouter;
        input x;
        real x;
        real r;
        begin
            fouter = fout(x, r);
            fouter = fouter + r;
        end
    endfunction
"#;

/// The parameters of the model of `pv` whose default value calls the functions: the name
/// and the default value
const VAR_PARAMS: [(&str, &str); 28] = [
    ("p_none", "fnone(1.0)"),
    ("p_const", "fconst(1.0)"),
    ("p_param", "fparam(2.0)"),
    ("p_expr", "fexpr(1.0)"),
    ("p_int", "fint(1.5)"),
    ("p_arr", "farr(1.0)"),
    ("p_arr0", "farr0(4.0)"),
    ("p_two", "ftwo(1.0)"),
    ("p_set", "fset(1.0)"),
    ("p_step", "fstep(1.0)"),
    // the same function twice in one value, and in the next parameter
    ("p_twice", "fstep(1.0) + fstep(1.0)"),
    ("p_step2", "fstep(2.0)"),
    ("p_count", "fcount(1.0) + fcount(1.0) + fcount(1.0)"),
    // a call that assigns the variable, then one that does not, with constants and with a
    // parameter
    ("p_path", "fpath(1.0) + fpath(-1.0)"),
    ("p_path_q", "fpath(q) + fpath(q - 5.0)"),
    ("p_str", "fstr(1.0)"),
    ("p_blk", "fblk(1.0)"),
    ("p_call", "fcall(1.0)"),
    // a call in the argument of a call
    ("p_nest", "fstep(fstep(1.0))"),
    ("p_warr", "fwarr('{1.0, 2.0}) + fwarr('{1.0, 2.0})"),
    ("p_out", "fouter(1.0)"),
    ("p_chain1", "c1(1.0)"),
    ("p_chain2", "c2(1.0)"),
    ("p_chain40", "c40(1.0)"),
    ("p_chain40b", "c40(2.0)"),
    // follows the instance
    ("p_follow", "fstep(qi)"),
    ("p_follow_q", "fparam(qi)"),
    ("p_last", "fstep(1.0)"),
];

/// The other declarations of `pv`: an integer, an array, a local parameter, parameters of
/// the instance and ranges
const VAR_DECLS: &str = r#"    parameter integer p_none_i = fnone_i(4);
    parameter integer p_intp = fstep(1.0);
    parameter real p_arrp[0:1] = '{fstep(1.0), fconst(1.0)};
    localparam real l_step = fstep(1.0) + fstep(1.0);
    (* type = "instance" *) parameter real i_step = fstep(1.0) + fconst(1.0);
    (* type = "instance" *) parameter real i_qi = fstep(qi);
    parameter real p_bound = 1.0 from [fconst(0.25):inf);
    parameter real p_excl = 1.0 exclude fstep(1.0);
    parameter real p_range = 1.0 exclude [fconst(2.0):fstep(2.0)];
    (* type = "instance" *) parameter real i_bound = 1.0 from [fstep(0.25):inf);
    (* desc = "p_none_i" *) integer o_p_none_i;
    (* desc = "p_intp" *) integer o_p_intp;
    (* desc = "p_arrp[0]" *) real o_p_arrp0;
    (* desc = "p_arrp[1]" *) real o_p_arrp1;
    (* desc = "l_step" *) real o_l_step;
    (* desc = "i_step" *) real o_i_step;
    (* desc = "i_qi" *) real o_i_qi;
    (* desc = "an" *) real o_an;
    (* desc = "an2" *) real o_an2;
"#;

/// The functions `c1` to `c<len>`, each with a variable that it reads before it assigns it
fn variable_chain(len: usize) -> String {
    let mut functions = String::from(
        "    analog function real c1;\n        input x;\n        real x;\n        real t = 2.0;\n        c1 = x * t;\n    endfunction\n",
    );
    for k in 2..=len {
        functions += &format!(
            "    analog function real c{k};\n        input x;\n        real x;\n        real t = 1.0;\n        begin\n            t = t + c{}(x);\n            c{k} = t;\n        end\n    endfunction\n",
            k - 1
        );
    }
    functions
}

fn variable_source() -> String {
    let mut src = String::from(VAR_FUNCTIONS);
    src += &variable_chain(40);
    for (name, value) in VAR_PARAMS {
        src += &format!("    parameter real {name} = {value};\n");
    }
    src += VAR_DECLS;
    for (name, _) in VAR_PARAMS {
        src += &format!("    (* desc = \"{name}\" *) real o_{name};\n");
    }
    src += "    analog begin\n";
    for (name, _) in VAR_PARAMS {
        src += &format!("        o_{name} = {name};\n");
    }
    src += "        o_p_none_i = p_none_i;\n        o_p_intp = p_intp;\n        o_p_arrp0 = p_arrp[0];\n        o_p_arrp1 = p_arrp[1];\n        o_l_step = l_step;\n        o_i_step = i_step;\n        o_i_qi = i_qi;\n";
    src += "        o_an = fstep(1.0);\n        o_an2 = fstep(1.0);\n";
    src + "        I(a, b) <+ q * V(a, b);\n    end\nendmodule\n"
}

/// The value of the real parameter or local parameter `name` of `pv` with `q` of the model
/// and `qi` as the instance has it. Each call starts with the initial values of the
/// variables of the function: `fstep(x)` is `3 * x` wherever it stands.
fn variable_value(name: &str, q: f64, qi: f64) -> f64 {
    let fpath = |x: f64| if x > 0.0 { 3.0 * x + 1.0 } else { 1.0 };
    match name {
        "p_none" => 1.0,
        "p_const" | "p_blk" | "p_chain1" | "p_arrp1" => 2.0,
        "p_param" => 2.0 * q,
        "p_expr" | "p_two" | "p_out" => 7.0,
        "p_int" => 4.5,
        "p_arr" => 21.0,
        "p_arr0" | "p_set" | "i_step" => 5.0,
        "p_step" | "p_chain2" | "p_last" | "p_arrp0" => 3.0,
        "p_twice" | "p_step2" | "p_count" | "l_step" => 6.0,
        "p_path" => 5.0,
        "p_path_q" => fpath(q) + fpath(q - 5.0),
        "p_str" => 1.0,
        "p_call" | "p_nest" => 9.0,
        // 2 + 1 + 20 from each call
        "p_warr" => 46.0,
        // 2 * x from the first function and 1 from each of the 39 above it
        "p_chain40" => 41.0,
        "p_chain40b" => 43.0,
        "p_follow" | "i_qi" => 3.0 * qi,
        "p_follow_q" => qi * q,
        _ => unreachable!("{name}"),
    }
}

/// The value of a parameter may call an analog function that has variables. A variable
/// starts with its initial value at each call (zero or the empty string without one), as
/// the set-up of the model and the set-up of each instance compute the value: one that the
/// function reads before it assigns it, an integer, a string, the elements of an array, a
/// variable of a named block of the function, one whose initial value reads a parameter or
/// calls a function, beside an array argument and an output argument; the same function
/// called twice in one value, in two parameters and in the argument of its own call; 1, 2
/// and 40 functions that each have a variable; in a default value of the model and of the
/// instance, of an integer and of an array, in a local parameter, in a bound and as a value
/// and a range that are excluded. With `-s` and without, for the model and for two
/// instances of it. (The compiler of record, commit c024c366, ended with a panic for such
/// a call: the variable was a value that the set-up does not have.)
///
/// The analog block calls the same function as before: there the variable is one place for
/// all calls, 3 and 4 in each evaluation, and with `-s` it is kept from one evaluation to
/// the next (3 and 4, then 5 and 6), as in the module `pv_an`, where only the analog block
/// calls the function. The set-up of an instance does not read or write what is kept: the
/// data of the instance are the same bytes before and after a set-up that does not start
/// the hidden state afresh, the parameters have the same values after it, and the next
/// evaluation goes on from what was kept.
pub fn const_function_variable() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [true, false] {
        let root_file = dir.join(format!("openvaf_param_const_function_variable_{compact}.va"));
        std::fs::write(&root_file, variable_source())?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "pv");

        // the parameters of `instance` of `model` are those of `q` and `qi`
        let check = |what: &str, model: &OsdiModel, instance: &OsdiInstance, q: f64, qi: f64| {
            let real = |name: &str| instance.real_opvar(model, desc.opvar_id(&format!("o_{name}")));
            for (name, _) in VAR_PARAMS {
                assert_eq!(real(name), variable_value(name, q, qi), "{what}: {name}");
            }
            for (name, value) in [("p_arrp0", "p_arrp0"), ("p_arrp1", "p_arrp1")] {
                assert_eq!(real(name), variable_value(value, q, qi), "{what}: {name}");
            }
            for name in ["l_step", "i_step", "i_qi"] {
                assert_eq!(real(name), variable_value(name, q, qi), "{what}: {name}");
            }
            let int = |name: &str| instance.int_opvar(model, desc.opvar_id(&format!("o_{name}")));
            assert_eq!([int("p_none_i"), int("p_intp")], [4, 3], "{what}: the integers");
            // what follows the instance has its value in the data of the instance
            for name in ["p_follow", "p_follow_q"] {
                let val = instance.real_param(model, desc.param_id(name));
                assert_eq!(val, Some(variable_value(name, q, qi)), "{what}: {name}");
            }
            for name in ["i_step", "i_qi"] {
                let val = instance.real_param(model, desc.param_id(name));
                assert_eq!(val, Some(variable_value(name, q, qi)), "{what}: {name}");
            }
        };

        // the set-up of the model: with q of the default and on the line of the model
        for q in [None, Some(5.0), Some(7.5), Some(-1.0)] {
            let given: Vec<_> = q.iter().map(|&q| ("q", Real(q))).collect();
            let model = model_with(desc, &given)?;
            let q = q.unwrap_or(3.0);
            let what = format!("compact={compact} q={q}");
            for (name, _) in VAR_PARAMS {
                // the model has what its own qi gives
                let val = model.real_param(desc.param_id(name));
                assert_eq!(val, variable_value(name, q, 2.0), "{what}, the model: {name}");
            }
            let ints = [
                model.int_param(desc.param_id("p_none_i")),
                model.int_param(desc.param_id("p_intp")),
            ];
            assert_eq!(ints, [4, 3], "{what}, the model");
            assert_eq!(model.real_array_param(desc.param_id("p_arrp")), [3.0, 2.0], "{what}");
            assert_eq!(model.real_param(desc.param_id("i_step")), 5.0, "{what}, the model");
            assert_eq!(model.real_param(desc.param_id("i_qi")), 6.0, "{what}, the model");

            // two instances of the model, and one that takes qi of the model
            for qi in [Some(5.0), None, Some(0.25)] {
                let given: Vec<_> = qi.iter().map(|&qi| ("qi", Real(qi))).collect();
                let (instance, _sim) = instance_with(&model, &given)?;
                let qi = qi.unwrap_or(2.0);
                check(&format!("{what} qi={qi}"), &model, &instance, q, qi);
            }
        }

        // The ranges: p_bound from [0.5:inf), p_excl exclude 3, p_range exclude [4:6], and
        // i_bound from [0.75:inf) of the instance
        let refused = |param: &str, val: f64| -> Result<bool> {
            let instance_param = param == "i_bound";
            let on_model: &[(&str, Val)] = if instance_param { &[] } else { &[(param, Real(val))] };
            let res = model_with(desc, on_model).and_then(|model| {
                let on_instance: &[(&str, Val)] =
                    if instance_param { &[(param, Real(val))] } else { &[] };
                instance_with(&model, on_instance).map(|_| ())
            });
            let Err(err) = res else { return Ok(false) };
            let expected = format!("value supplied for parameter '{param}' is out of bounds");
            assert!(format!("{err:?}").contains(&expected), "compact={compact} {param}={val}");
            Ok(true)
        };
        for (param, val, expected) in [
            ("p_bound", 0.4, true),
            ("p_bound", 0.5, false),
            ("p_bound", 2.0, false),
            ("p_excl", 3.0, true),
            ("p_excl", 2.0, false),
            ("p_excl", 4.0, false),
            ("p_range", 3.9, false),
            ("p_range", 4.0, true),
            ("p_range", 5.0, true),
            ("p_range", 6.0, true),
            ("p_range", 6.5, false),
            ("p_range", 8.0, false),
            ("i_bound", 0.7, true),
            ("i_bound", 0.75, false),
            ("i_bound", 0.5, true),
        ] {
            assert_eq!(refused(param, val)?, expected, "compact={compact}: {param}={val}");
        }

        // The analog block, and what the set-up of an instance leaves of what is kept: the
        // module with the parameters beside the one without them
        let kept = if compact {
            [[3.0, 4.0], [3.0, 4.0], [3.0, 4.0], [3.0, 4.0]]
        } else {
            [[3.0, 4.0], [5.0, 6.0], [7.0, 8.0], [9.0, 10.0]]
        };
        for name in ["pv_an", "pv"] {
            let desc = module(libs, name);
            let what = format!("compact={compact} {name}");
            let model = model_with(desc, &[])?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 1.0);
            sim.set_voltage("b", 0.0);
            let instance = instance;
            let mut eval = || {
                instance.eval(&model, &mut sim, OP);
                let an = instance.real_opvar(&model, desc.opvar_id("o_an"));
                let an2 = instance.real_opvar(&model, desc.opvar_id("o_an2"));
                instance.accept(&model, 0.0, 0.0);
                [an, an2]
            };
            let data = || {
                let size = desc.instance_size as usize;
                unsafe { std::slice::from_raw_parts(instance.data as *const u8, size) }.to_vec()
            };
            assert_eq!([eval(), eval()], [kept[0], kept[1]], "{what}: two evaluations");
            // a set-up that does not start the hidden state afresh, and one more
            for n in 0..2 {
                let before = data();
                instance.setup_again(&model, desc.num_terminals, 300.0, false)?;
                assert!(before == data(), "{what}: the data of the instance, set-up {n}");
            }
            if name == "pv" {
                for (param, value) in [("i_step", 5.0), ("i_qi", 6.0), ("p_follow", 6.0)] {
                    let val = instance.real_param(&model, desc.param_id(param));
                    assert_eq!(val, Some(value), "{what}: {param} after the set-ups");
                }
            }
            assert_eq!([eval(), eval()], [kept[2], kept[3]], "{what}: after the set-ups");
            // a set-up that starts the hidden state afresh
            instance.setup_again(&model, desc.num_terminals, 300.0, true)?;
            assert_eq!(eval(), kept[0], "{what}: after a set-up that starts afresh");
            if name == "pv" {
                let step = instance.real_opvar(&model, desc.opvar_id("o_p_step"));
                assert_eq!(step, 3.0, "{what}: p_step in the last evaluation");
            }
        }
    }
    Ok(())
}

/// The functions of the module `pl` of [`const_function_loop`]: each has a loop whose
/// statement reads an argument of the function
const LOOP_FUNCTIONS: &str = r#"`include "disciplines.vams"
module pl(a, b);
    inout a, b;
    electrical a, b;
    parameter integer n = 4;
    (* type = "instance" *) parameter integer ni = 2;
    analog function real ffor;
        input x, count;
        real x;
        integer count;
        integer i;
        begin
            ffor = 0.0;
            for (i = 0; i < count; i = i + 1)
                ffor = ffor + x;
        end
    endfunction
    analog function real fwhile;
        input x, count;
        real x;
        integer count;
        integer i;
        begin
            fwhile = 0.0;
            i = 0;
            while (i < count) begin
                fwhile = fwhile + x;
                i = i + 1;
            end
        end
    endfunction
    analog function real frepeat;
        input x, count;
        real x;
        integer count;
        begin
            frepeat = 0.0;
            repeat (count)
                frepeat = frepeat + x;
        end
    endfunction
    // a loop in a loop, and the three kinds in each other
    analog function real fnest2;
        input x, count;
        real x;
        integer count;
        integer i, j;
        begin
            fnest2 = 0.0;
            for (i = 0; i < count; i = i + 1)
                for (j = 0; j < count; j = j + 1)
                    fnest2 = fnest2 + x;
        end
    endfunction
    analog function real fnest3;
        input x, count;
        real x;
        integer count;
        integer i, j;
        begin
            fnest3 = 0.0;
            for (i = 0; i < count; i = i + 1) begin
                j = 0;
                while (j < count) begin
                    repeat (count)
                        fnest3 = fnest3 + x;
                    j = j + 1;
                end
            end
        end
    endfunction
    // the count is a parameter that the function reads
    analog function real fparam;
        input x;
        real x;
        integer i;
        begin
            fparam = 0.0;
            for (i = 0; i < n; i = i + 1)
                fparam = fparam + x;
        end
    endfunction
    // with a variable of the function that has an initial value
    analog function real fvar;
        input x, count;
        real x;
        integer count;
        integer i;
        real acc = 100.0;
        begin
            for (i = 0; i < count; i = i + 1)
                acc = acc + x;
            fvar = acc;
        end
    endfunction
    // left with a break statement
    analog function real fbreak;
        input x, count;
        real x;
        integer count;
        integer i;
        begin
            fbreak = 0.0;
            for (i = 0; i < 1000; i = i + 1) begin
                if (i == count)
                    break;
                fbreak = fbreak + x;
            end
        end
    endfunction
    // left with a return statement, with a value
    analog function real fret;
        input x, count;
        real x;
        integer count;
        integer i;
        begin
            fret = 0.0;
            for (i = 0; i < 1000; i = i + 1) begin
                if (i == count)
                    return fret + 0.5;
                fret = fret + x;
            end
        end
    endfunction
    // a product: each pass reads what the pass before left
    analog function real fpow;
        input x, count;
        real x;
        integer count;
        integer i;
        begin
            fpow = 1.0;
            for (i = 0; i < count; i = i + 1)
                fpow = fpow * x;
        end
    endfunction
    // a function that calls two of them
    analog function real fboth;
        input x, count;
        real x;
        integer count;
        fboth = ffor(x, count) + 2.0 * fwhile(x, count);
    endfunction
"#;

/// The parameters of the model of `pl` whose default value calls the functions: the name
/// and the default value
const LOOP_PARAMS: [(&str, &str); 31] = [
    ("p_for0", "ffor(1.5, 0)"),
    ("p_for1", "ffor(1.5, 1)"),
    ("p_for2", "ffor(1.5, 2)"),
    ("p_for10", "ffor(1.5, 10)"),
    ("p_for1000", "ffor(0.5, 1000)"),
    ("p_while0", "fwhile(1.5, 0)"),
    ("p_while1", "fwhile(1.5, 1)"),
    ("p_while2", "fwhile(1.5, 2)"),
    ("p_while10", "fwhile(1.5, 10)"),
    ("p_while1000", "fwhile(0.5, 1000)"),
    ("p_repeat0", "frepeat(1.5, 0)"),
    ("p_repeat1", "frepeat(1.5, 1)"),
    ("p_repeat2", "frepeat(1.5, 2)"),
    ("p_repeat10", "frepeat(1.5, 10)"),
    ("p_repeat1000", "frepeat(0.5, 1000)"),
    ("p_nest2", "fnest2(1.0, 10)"),
    ("p_nest2k", "fnest2(0.5, 1000)"),
    ("p_nest3", "fnest3(1.0, 10)"),
    ("p_nest3b", "fnest3(0.5, 2)"),
    // the count is a parameter: read by the function, and as an argument
    ("p_param", "fparam(1.5)"),
    ("p_for_n", "ffor(1.0, n)"),
    ("p_while_n", "fwhile(2.0, n)"),
    ("p_repeat_n", "frepeat(2.0, n)"),
    ("p_var", "fvar(1.0, 3)"),
    ("p_var2", "fvar(1.0, 3) + fvar(1.0, 2)"),
    ("p_break", "fbreak(1.0, 7)"),
    ("p_pow", "fpow(2.0, 10)"),
    ("p_pow1000", "fpow(2.0, 1000)"),
    ("p_both", "fboth(1.0, 10)"),
    // follows the instance
    ("p_follow", "ffor(2.0, ni)"),
    ("p_last", "ffor(1.5, 2)"),
];

const LOOP_DECLS: &str = r#"    parameter integer p_intp = ffor(1.0, 1000);
    parameter real p_arrp[0:1] = '{ffor(1.0, 3), frepeat(1.0, 5)};
    localparam real l_for = ffor(1.5, 10);
    (* type = "instance" *) parameter real i_for = ffor(1.0, ni);
    localparam real l_break = fbreak(1.0, 7);
    (* type = "instance" *) parameter real i_break = fbreak(2.0, ni);
    localparam real l_ret = fret(1.0, 7);
    (* type = "instance" *) parameter real i_ret = fret(2.0, ni);
    parameter real p_ret = fret(1.0, n);
    parameter real p_bound = 20.0 from [ffor(1.5, 10):inf);
    parameter real p_excl = 1.0 exclude fwhile(0.5, 1000);
    (* desc = "p_intp" *) integer o_p_intp;
    (* desc = "p_arrp[0]" *) real o_p_arrp0;
    (* desc = "p_arrp[1]" *) real o_p_arrp1;
    (* desc = "l_for" *) real o_l_for;
    (* desc = "i_for" *) real o_i_for;
    (* desc = "l_break" *) real o_l_break;
    (* desc = "i_break" *) real o_i_break;
    (* desc = "l_ret" *) real o_l_ret;
    (* desc = "i_ret" *) real o_i_ret;
    (* desc = "p_ret" *) real o_p_ret;
"#;

fn loop_source() -> String {
    let mut src = String::from(LOOP_FUNCTIONS);
    for (name, value) in LOOP_PARAMS {
        src += &format!("    parameter real {name} = {value};\n");
    }
    src += LOOP_DECLS;
    for (name, _) in LOOP_PARAMS {
        src += &format!("    (* desc = \"{name}\" *) real o_{name};\n");
    }
    src += "    analog begin\n";
    for (name, _) in LOOP_PARAMS {
        src += &format!("        o_{name} = {name};\n");
    }
    src += "        o_p_intp = p_intp;\n        o_p_arrp0 = p_arrp[0];\n        o_p_arrp1 = p_arrp[1];\n        o_l_for = l_for;\n        o_i_for = i_for;\n        o_l_break = l_break;\n        o_i_break = i_break;\n        o_l_ret = l_ret;\n        o_i_ret = i_ret;\n        o_p_ret = p_ret;\n";
    src + "        I(a, b) <+ n * V(a, b);\n    end\nendmodule\n"
}

/// The value of the real parameter `name` of `pl` with `n` of the model and `ni` as the
/// instance has it
fn loop_value(name: &str, n: i32, ni: i32) -> f64 {
    let (n, ni) = (f64::from(n), f64::from(ni));
    match name {
        "p_for0" | "p_while0" | "p_repeat0" => 0.0,
        "p_for1" | "p_while1" | "p_repeat1" => 1.5,
        "p_for2" | "p_while2" | "p_repeat2" | "p_last" | "p_arrp0" => 3.0,
        "p_for10" | "p_while10" | "p_repeat10" | "l_for" => 15.0,
        "p_for1000" | "p_while1000" | "p_repeat1000" => 500.0,
        "p_nest2" => 100.0,
        "p_nest2k" => 500000.0,
        "p_nest3" => 1000.0,
        "p_nest3b" => 4.0,
        "p_param" => 1.5 * n,
        "p_for_n" => n,
        "p_while_n" | "p_repeat_n" => 2.0 * n,
        "p_var" => 103.0,
        "p_var2" => 205.0,
        "p_break" => 7.0,
        "p_pow" => 1024.0,
        "p_pow1000" => 2f64.powi(1000),
        "p_both" => 30.0,
        "p_follow" => 2.0 * ni,
        "p_arrp1" => 5.0,
        "i_for" => ni,
        "l_break" => 7.0,
        "i_break" => 2.0 * ni,
        "l_ret" => 7.5,
        // 1000 passes end the loop before the return statement is reached
        "i_ret" => 2.0 * ni + if ni < 1000.0 { 0.5 } else { 0.0 },
        "p_ret" => n + if n < 1000.0 { 0.5 } else { 0.0 },
        _ => unreachable!("{name}"),
    }
}

/// The value of a parameter may call an analog function with a loop whose statement reads
/// an argument of the function: `for`, `while` and `repeat` with 0, 1, 2, 10 and 1000
/// passes, a loop in a loop (10 times 10 and 1000 times 1000 passes) and the three kinds
/// in each other, a count that is a parameter (read by the function and given as an
/// argument: 0, 1, 4 and 1000 on the line of the model), a loop that a break statement
/// or a return statement leaves (also in a parameter of the instance and in a local
/// parameter, where the compiler of record ended with a panic for any jump statement of
/// a called function), one that adds to a variable of the function which has an initial value, a
/// product, and a function that calls two functions with loops; in a default value of the
/// model and of the instance, of an integer and of an array, in a local parameter, in a
/// bound and as a value that is excluded. With `-s` and without, for the model and for
/// three instances of it. (The compiler of record, commit c024c366, ended with a panic for
/// such a call: what the loop read of the function was a value that nothing defined.)
pub fn const_function_loop() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [true, false] {
        let root_file = dir.join(format!("openvaf_param_const_function_loop_{compact}.va"));
        std::fs::write(&root_file, loop_source())?;
        let desc = module(compile_and_load_modules(&root_file, compact), "pl");

        for n in [None, Some(0), Some(1), Some(1000)] {
            let given: Vec<_> = n.iter().map(|&n| ("n", Int(n))).collect();
            let model = model_with(desc, &given)?;
            let n = n.unwrap_or(4);
            let what = format!("compact={compact} n={n}");
            for (name, _) in LOOP_PARAMS {
                // the model has what its own ni gives
                let val = model.real_param(desc.param_id(name));
                assert_eq!(val, loop_value(name, n, 2), "{what}, the model: {name}");
            }
            assert_eq!(model.int_param(desc.param_id("p_intp")), 1000, "{what}, the model");
            assert_eq!(model.real_array_param(desc.param_id("p_arrp")), [3.0, 5.0], "{what}");
            assert_eq!(model.real_param(desc.param_id("i_for")), 2.0, "{what}, the model");

            for ni in [Some(3), None, Some(1000), Some(0)] {
                let given: Vec<_> = ni.iter().map(|&ni| ("ni", Int(ni))).collect();
                let (instance, _sim) = instance_with(&model, &given)?;
                let ni = ni.unwrap_or(2);
                let what = format!("{what} ni={ni}");
                let real =
                    |name: &str| instance.real_opvar(&model, desc.opvar_id(&format!("o_{name}")));
                for (name, _) in LOOP_PARAMS {
                    assert_eq!(real(name), loop_value(name, n, ni), "{what}: {name}");
                }
                for name in ["p_arrp0", "p_arrp1", "l_for", "i_for"] {
                    assert_eq!(real(name), loop_value(name, n, ni), "{what}: {name}");
                }
                // a jump statement in a parameter of the instance and in a local parameter
                for name in ["l_break", "i_break", "l_ret", "i_ret", "p_ret"] {
                    assert_eq!(real(name), loop_value(name, n, ni), "{what}: {name}");
                }
                let intp = instance.int_opvar(&model, desc.opvar_id("o_p_intp"));
                assert_eq!(intp, 1000, "{what}: p_intp");
                for name in ["p_follow", "i_for"] {
                    let val = instance.real_param(&model, desc.param_id(name));
                    assert_eq!(val, Some(loop_value(name, n, ni)), "{what}: {name}");
                }
            }
        }

        // The ranges: p_bound from [15:inf) and p_excl exclude 500
        for (param, val, expected) in [
            ("p_bound", 14.5, true),
            ("p_bound", 15.0, false),
            ("p_bound", 1e3, false),
            ("p_excl", 500.0, true),
            ("p_excl", 499.5, false),
            ("p_excl", 0.5, false),
        ] {
            let res = model_with(desc, &[(param, Real(val))]);
            let refused = match res {
                Ok(_) => false,
                Err(err) => {
                    let expected =
                        format!("value supplied for parameter '{param}' is out of bounds");
                    let msg = format!("{err:?}");
                    assert!(msg.contains(&expected), "compact={compact} {param}={val}: {msg}");
                    true
                }
            };
            assert_eq!(refused, expected, "compact={compact}: {param}={val} is refused");
        }
    }
    Ok(())
}

/// The statement of the function `f1` of [`const_function_fatal`], in which `$fatal`
/// always runs: as the first statement, as the last one, and under a condition that the
/// argument of the call, 1.0, makes true
const ALWAYS_FATAL: [&str; 3] = [
    "begin $fatal(0, \"no\"); f1 = x; end",
    "begin f1 = x; $fatal(0, \"no\"); end",
    "begin if (x > 0.0) $fatal(0, \"no\"); f1 = x; end",
];

/// `$fatal` under a condition that a parameter decides, in a function that a parameter of
/// the model calls: the module `pfm`
const FATAL_MODEL: &str = r#"`include "disciplines.vams"
module pfm(a, b);
    inout a, b;
    electrical a, b;
    parameter real q = 3.0;
    analog function real g;
        input x;
        real x;
        begin
            if (q > 5.0)
                $fatal(0, "q is %g", q);
            g = 2.0 * x;
        end
    endfunction
    analog function real ga;
        input x;
        real x;
        begin
            if (x > 5.0)
                $fatal(0, "x is %g", x);
            ga = 2.0 * x;
        end
    endfunction
    parameter real pm = g(1.0);
    parameter real pa = ga(q);
    parameter real pn = ga(-1.0);
    parameter real pb = 4.0 from [g(1.0):inf);
    (* desc = "pm" *) real o_pm;
    (* desc = "pa" *) real o_pa;
    (* desc = "pn" *) real o_pn;
    analog begin
        o_pm = pm;
        o_pa = pa;
        o_pn = pn;
        I(a, b) <+ pb * V(a, b);
    end
endmodule
"#;

/// The same in a function that a parameter of the instance, a local parameter and a
/// parameter of the model that follows the instance call: the module `pfi`
const FATAL_INSTANCE: &str = r#"`include "disciplines.vams"
module pfi(a, b);
    inout a, b;
    electrical a, b;
    parameter real q = 3.0;
    (* type = "instance" *) parameter real qi = 2.0;
    analog function real g;
        input x;
        real x;
        begin
            if (q > 5.0)
                $fatal(0, "q is %g", q);
            g = 2.0 * x;
        end
    endfunction
    analog function real gi;
        input x;
        real x;
        begin
            if (qi > 5.0)
                $fatal(0, "qi is %g", qi);
            gi = 2.0 * x;
        end
    endfunction
    (* type = "instance" *) parameter real pi = g(1.5);
    localparam real pl = g(2.5);
    (* type = "instance" *) parameter real pii = gi(1.5);
    localparam real pli = gi(2.5);
    parameter real pf = gi(3.5);
    (* desc = "pi" *) real o_pi;
    (* desc = "pl" *) real o_pl;
    (* desc = "pii" *) real o_pii;
    (* desc = "pli" *) real o_pli;
    (* desc = "pf" *) real o_pf;
    analog begin
        o_pi = pi;
        o_pl = pl;
        o_pii = pii;
        o_pli = pli;
        o_pf = pf;
        I(a, b) <+ q * V(a, b);
    end
endmodule
"#;

/// The places of [`CONST_REFUSED_PLACES`] in which the call is the default value of a
/// parameter that the simulator can give
const FATAL_DEFAULT_PLACES: [usize; 5] = [0, 1, 2, 3, 11];

/// `$fatal` that always runs in an analog function that a parameter calls, itself or
/// through 2 and 39 further functions, with `-s` and without, in every place of
/// [`CONST_REFUSED_PLACES`]. In a bound of a range, in a value or a range that is
/// excluded and in the value of a local parameter it is an error of the compiler for the
/// parameter, as no value could pass: the source is refused without a panic and without a
/// file beside the source. The error is found in the compiled set-up, so the source itself
/// has no diagnostic. (The message, which names the parameter and `$fatal`, is in the test
/// `cli::fatal_in_param` of the driver.) In the default value of a parameter that can be
/// given ([`FATAL_DEFAULT_PLACES`]) the source compiles, without a message: the parameter
/// has to be given ([`const_function_fatal_default`]). (The compiler of record, commit
/// c024c366, ended with a panic in every place.)
///
/// `$fatal` under a condition that a parameter decides compiles, and the set-up ends with
/// it where the condition holds: the set-up of the model for a parameter of the model (as
/// before) and for a local parameter that reads the model only (`pl`), and the set-up of
/// the instance for a parameter of the instance, a local parameter and a parameter of the
/// model that follows the instance (for these the compiler of record ended with a panic;
/// see [`const_function_fatal_places`]).
pub fn const_function_fatal() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    let mut count = 0;
    for compact in [true, false] {
        for (n, body) in ALWAYS_FATAL.iter().enumerate() {
            for len in [1, 3, 40] {
                let call = format!("f{len}(1.0)");
                for (m, (decl, used)) in CONST_REFUSED_PLACES.iter().enumerate() {
                    let decl = decl.replace('E', &call);
                    let src = format!(
                        "`include \"disciplines.vams\"\nmodule m(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    parameter real q = 3.0;\n{}    {decl}\n    analog begin\n        I(a, b) <+ {used} * V(a, b);\n        I(c, b) <+ V(c, b);\n    end\nendmodule\n",
                        function_chain(len, body)
                    );
                    let stem =
                        format!("openvaf_param_const_function_fatal_{n}_{len}_{m}_{compact}");
                    let (outcome, diagnostics, left) = outcome_of(&dir, &stem, &src, compact)?;
                    count += 1;
                    // a default value compiles, to the library and nothing else
                    let as_expected = if FATAL_DEFAULT_PLACES.contains(&m) {
                        outcome.as_deref() == Some("compiled")
                            && left == [library_name(&stem, compact)]
                    } else {
                        outcome.is_none() && left.is_empty()
                    };
                    if !as_expected || !diagnostics.is_empty() {
                        let mode = if compact { "" } else { " (-s)" };
                        let outcome = outcome.unwrap_or_else(|| "refused".to_owned());
                        wrong.push(format!(
                            "`{body}` `{decl}` through {len}{mode}: {outcome}, left {left:?}, diagnostics: {diagnostics}"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} sources are not refused, or for a default value compiled, without a diagnostic of the source:\n{}",
        wrong.len(),
        wrong.iter().take(30).cloned().collect::<Vec<_>>().join("\n")
    );

    const FATAL: &str = "Verilog-A $fatal was called";
    for compact in [true, false] {
        // a parameter of the model: the set-up of the model ends with $fatal for q > 5
        let root_file = dir.join(format!("openvaf_param_const_function_fatal_model_{compact}.va"));
        std::fs::write(&root_file, FATAL_MODEL)?;
        let desc = module(compile_and_load_modules(&root_file, compact), "pfm");
        for q in [None, Some(5.0), Some(-2.0)] {
            let given: Vec<_> = q.iter().map(|&q| ("q", Real(q))).collect();
            let model = model_with(desc, &given)?;
            let q = q.unwrap_or(3.0);
            let (instance, _sim) = instance_with(&model, &[])?;
            let read = |name: &str| instance.real_opvar(&model, desc.opvar_id(name));
            assert_eq!(
                [read("o_pm"), read("o_pa"), read("o_pn")],
                [2.0, 2.0 * q, -2.0],
                "compact={compact} q={q}"
            );
        }
        // what the set-up ends with: `Some(true)` if that is `expected`
        let ends_with = |err: Option<mini_harness::Failed>, expected: &str| {
            err.map(|err| format!("{err:?}").contains(expected))
        };
        for q in [5.5, 7.0, 1e6] {
            let err = model_with(desc, &[("q", Real(q))]).err();
            assert_eq!(ends_with(err, FATAL), Some(true), "compact={compact} q={q}: the set-up");
        }
        // the range of pb is [2:inf) where the set-up goes on
        let err = model_with(desc, &[("pb", Real(1.5))]).err();
        let expected = "value supplied for parameter 'pb' is out of bounds";
        assert_eq!(ends_with(err, expected), Some(true), "compact={compact}");

        // of the instance: the set-up of the instance ends with $fatal for qi > 5
        let root_file =
            dir.join(format!("openvaf_param_const_function_fatal_instance_{compact}.va"));
        std::fs::write(&root_file, FATAL_INSTANCE)?;
        let desc = module(compile_and_load_modules(&root_file, compact), "pfi");
        let model = model_with(desc, &[])?;
        for qi in [None, Some(5.0), Some(-2.0)] {
            let given: Vec<_> = qi.iter().map(|&qi| ("qi", Real(qi))).collect();
            let (instance, _sim) = instance_with(&model, &given)?;
            let read = |name: &str| instance.real_opvar(&model, desc.opvar_id(name));
            assert_eq!(
                [read("o_pi"), read("o_pl"), read("o_pii"), read("o_pli"), read("o_pf")],
                [3.0, 5.0, 3.0, 5.0, 7.0],
                "compact={compact} qi={qi:?}"
            );
        }
        for qi in [5.5, 7.0, 1e6] {
            let err = instance_with(&model, &[("qi", Real(qi))]).err();
            assert_eq!(ends_with(err, FATAL), Some(true), "compact={compact} qi={qi}: the set-up");
        }
        // pl reads the model only: the set-up of the model ends with its `$fatal`
        let err = model_with(desc, &[("q", Real(7.0))]).err();
        assert_eq!(ends_with(err, FATAL), Some(true), "compact={compact} q=7: the model");
    }
    Ok(())
}

/// The modules of [`follows_function_more`]. `pj`: pairs of parameters of the model,
/// `d_<case>` with a read written in the parameter itself and `f_<case>` with the same
/// read in an analog function that the parameter calls, for strings and an output
/// argument. `pj2`: a function of the same name as
/// one of `pj`, which reads a parameter of the model only. `pj_top`: an instance of
/// `pj_leaf`, whose parameters are those of the module above it.
const FOLLOW_MORE: &str = r#"`include "disciplines.vams"
module pj(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real qi = 2.0;
    (* type = "instance" *) parameter string si = "one";
    parameter real g = 3.0;
    // a string that the function compares
    analog function real fcmp;
        input x;
        real x;
        fcmp = (si == "two") ? 10.0 * x : x;
    endfunction
    parameter real d_cmp = (si == "two") ? 10.0 * g : g;
    parameter real f_cmp = fcmp(g);
    analog function integer fcmp_i;
        input n;
        integer n;
        fcmp_i = (si == "two") ? n : -n;
    endfunction
    parameter integer d_cmp_i = (si == "two") ? 4 : -4;
    parameter integer f_cmp_i = fcmp_i(4);
    // a function whose value is a string
    analog function string fsize;
        input x;
        real x;
        fsize = (qi > x) ? "big" : "small";
    endfunction
    parameter string d_size = (qi > 3.0) ? "big" : "small";
    parameter string f_size = fsize(3.0);
    analog function string fname;
        input x;
        real x;
        fname = si;
    endfunction
    parameter string d_name = si;
    parameter string f_name = fname(0.0);
    // a string parameter
    analog function real fe;
        input x;
        real x;
        fe = x * qi;
    endfunction
    parameter string d_str = (g * qi > 10.0) ? "big" : "small";
    parameter string f_str = (fe(g) > 10.0) ? "big" : "small";
    // a function with an output argument
    analog function real fo;
        input x;
        output y;
        real x, y;
        begin
            y = x * qi;
            fo = y + 1.0;
        end
    endfunction
    analog function real fw;
        input x;
        real x;
        fw = fo(x, fw);
    endfunction
    parameter real d_out = g * qi + 1.0;
    parameter real f_out = fw(g);
    (* desc = "d_cmp" *) real o_d_cmp;
    (* desc = "f_cmp" *) real o_f_cmp;
    (* desc = "d_cmp_i" *) integer o_d_cmp_i;
    (* desc = "f_cmp_i" *) integer o_f_cmp_i;
    (* desc = "d_size" *) string o_d_size;
    (* desc = "f_size" *) string o_f_size;
    (* desc = "d_name" *) string o_d_name;
    (* desc = "f_name" *) string o_f_name;
    (* desc = "d_str" *) string o_d_str;
    (* desc = "f_str" *) string o_f_str;
    (* desc = "d_out" *) real o_d_out;
    (* desc = "f_out" *) real o_f_out;
    analog begin
        o_d_cmp = d_cmp;
        o_f_cmp = f_cmp;
        o_d_cmp_i = d_cmp_i;
        o_f_cmp_i = f_cmp_i;
        o_d_size = d_size;
        o_f_size = f_size;
        o_d_name = d_name;
        o_f_name = f_name;
        o_d_str = d_str;
        o_f_str = f_str;
        o_d_out = d_out;
        o_f_out = f_out;
        I(a, b) <+ g * V(a, b);
    end
endmodule

module pj2(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real qi = 2.0;
    parameter real g = 3.0;
    analog function real fe;
        input x;
        real x;
        fe = x * g;
    endfunction
    parameter real f_mul = fe(2.0);
    (* desc = "f_mul" *) real o_f_mul;
    analog begin
        o_f_mul = f_mul;
        I(a, b) <+ qi * V(a, b);
    end
endmodule

module pj_leaf(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real qi = 2.0;
    parameter real g = 3.0;
    analog function real fe;
        input x;
        real x;
        fe = x * qi;
    endfunction
    parameter real d_mul = g * qi;
    parameter real f_mul = fe(g);
    analog I(a, b) <+ (d_mul + f_mul) * V(a, b);
endmodule

module pj_top(a, b);
    inout a, b;
    electrical a, b;
    pj_leaf x1(a, b);
endmodule
"#;

/// What [`follows_function`] does not hold of a parameter of the model that calls an
/// analog function which reads a parameter of the instance: each `f_<case>` beside its
/// `d_<case>`, for two instances of one model (`qi = 5` and `si = "two"`, and neither), with
/// `-s` and without. A string that the function compares, for a real and for an integer; a
/// function whose value is a string; a string parameter; a function with an output
/// argument; a function of the same name in another module of the file, which reads a
/// parameter of the model only and does not make its parameter follow; and the module of
/// an instance, whose parameters are those of the module above it.
pub fn follows_function_more() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [true, false] {
        let root_file =
            dir.join(format!("openvaf_param_dependence_follows_function_more_{compact}.va"));
        std::fs::write(&root_file, FOLLOW_MORE)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "pj");
        let model = model_with(desc, &[])?;
        // (what the instance is given, cmp, cmp_i, size, name, str, out)
        let sets: [(&[(&str, Val)], f64, i32, &str, &str, &str, f64); 2] = [
            (&[("qi", Real(5.0)), ("si", Str(c"two"))], 30.0, 4, "big", "two", "big", 16.0),
            (&[], 3.0, -4, "small", "one", "small", 7.0),
        ];
        let instances = sets
            .iter()
            .map(|set| instance_with(&model, set.0).map(|(instance, _)| instance))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (n, (set, instance)) in sets.iter().zip(&instances).enumerate() {
            let what = format!("compact={compact}, instance {n}");
            let &(_, cmp, cmp_i, size, name, str, out) = set;
            for (case, expected) in [("cmp", cmp), ("out", out)] {
                for param in [format!("d_{case}"), format!("f_{case}")] {
                    assert_real(&what, instance, &model, &param, expected);
                }
            }
            for param in ["d_cmp_i", "f_cmp_i"] {
                assert_int(&what, instance, &model, param, cmp_i);
            }
            for (case, expected) in [("size", size), ("name", name), ("str", str)] {
                for param in [format!("d_{case}"), format!("f_{case}")] {
                    assert_str(&what, instance, &model, &param, expected);
                }
            }
        }

        // a function of the same name that reads a parameter of the model only
        let desc = module(libs, "pj2");
        let model = model_with(desc, &[])?;
        let (instance, _sim) = instance_with(&model, &[("qi", Real(5.0))])?;
        let read = instance.real_opvar(&model, desc.opvar_id("o_f_mul"));
        assert_eq!(read, 6.0, "compact={compact}: pj2");
        assert_eq!(instance.real_param(&model, desc.param_id("f_mul")), None, "compact={compact}");

        // the module of an instance
        let desc = module(libs, "pj_top");
        let model = model_with(desc, &[])?;
        for (qi, expected) in [(Some(5.0), 15.0), (None, 6.0), (Some(0.25), 0.75)] {
            let given: Vec<_> = qi.iter().map(|&qi| ("x1__qi", Real(qi))).collect();
            let (instance, _sim) = instance_with(&model, &given)?;
            for param in ["x1__d_mul", "x1__f_mul"] {
                let val = instance.real_param(&model, desc.param_id(param));
                assert_eq!(val, Some(expected), "compact={compact}: pj_top, qi={qi:?}, {param}");
            }
        }
        assert_eq!(model.real_param(desc.param_id("x1__f_mul")), 6.0, "compact={compact}");
    }
    Ok(())
}

/// The module `pjv` of [`follows_function_variable`]: pairs of parameters of the model,
/// `d_<case>` with a read written in the parameter itself and `f_<case>` with the same
/// read in the initial value of a variable of an analog function that the parameter calls
const FOLLOW_VARIABLE: &str = r#"`include "disciplines.vams"
module pjv(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real qi = 2.0;
    parameter real g = 3.0;
    analog function real fe;
        input x;
        real x;
        fe = x * qi;
    endfunction
    // the initial value reads the parameter of the instance
    analog function real fvar;
        input x;
        real x;
        real t = qi;
        fvar = x * t;
    endfunction
    parameter real d_var = 3.0 * qi;
    parameter real f_var = fvar(3.0);
    // it calls a function that reads it
    analog function real fvar2;
        input x;
        real x;
        real t = fe(2.0);
        fvar2 = x + t;
    endfunction
    parameter real d_var2 = 3.0 + 2.0 * qi;
    parameter real f_var2 = fvar2(3.0);
    // it asks whether it is given
    analog function real fgiven;
        input x;
        real x;
        real t = $param_given(qi) ? 1.0 : 2.0;
        fgiven = x * t;
    endfunction
    parameter real d_given = 3.0 * ($param_given(qi) ? 1.0 : 2.0);
    parameter real f_given = fgiven(3.0);
    // a variable of a named block of the function, and one that the function does not use
    analog function real fblk;
        input x;
        real x;
        begin : blk
            real t = qi;
            fblk = x * t + 1.0;
        end
    endfunction
    parameter real d_blk = 3.0 * qi + 1.0;
    parameter real f_blk = fblk(3.0);
    analog function real funused;
        input x;
        real x;
        real t = qi;
        funused = 2.0 * x;
    endfunction
    parameter real d_unused = 0.0 * qi + 6.0;
    parameter real f_unused = funused(3.0);
    // in a range
    parameter real d_lim = 0.5 from [0:qi);
    parameter real f_lim = 0.5 from [0:fvar(1.0));
    // the initial value reads a parameter of the model only
    analog function real fvarm;
        input x;
        real x;
        real t = g;
        fvarm = x * t;
    endfunction
    parameter real d_model = 3.0 * g;
    parameter real f_model = fvarm(3.0);
    (* desc = "d_var" *) real o_d_var;
    (* desc = "f_var" *) real o_f_var;
    (* desc = "d_var2" *) real o_d_var2;
    (* desc = "f_var2" *) real o_f_var2;
    (* desc = "d_given" *) real o_d_given;
    (* desc = "f_given" *) real o_f_given;
    (* desc = "d_blk" *) real o_d_blk;
    (* desc = "f_blk" *) real o_f_blk;
    (* desc = "d_unused" *) real o_d_unused;
    (* desc = "f_unused" *) real o_f_unused;
    (* desc = "d_model" *) real o_d_model;
    (* desc = "f_model" *) real o_f_model;
    analog begin
        o_d_var = d_var;
        o_f_var = f_var;
        o_d_var2 = d_var2;
        o_f_var2 = f_var2;
        o_d_given = d_given;
        o_f_given = f_given;
        o_d_blk = d_blk;
        o_f_blk = f_blk;
        o_d_unused = d_unused;
        o_f_unused = f_unused;
        o_d_model = d_model;
        o_f_model = f_model;
        I(a, b) <+ (d_lim + f_lim) * V(a, b);
    end
endmodule
"#;

/// The initial value of a variable of an analog function is computed with the value of
/// the parameter that calls the function, at each call. So what it reads is read by the
/// parameter: `real t = qi;` in the function makes a parameter of the model that calls it
/// follow the instance like `x * qi` in a statement of the function does
/// ([`follows_function`]), also through a function that the initial value calls, with
/// `$param_given(qi)`, for a variable of a named block and for one that the function does
/// not use, and in a range. Each `f_<case>` beside its `d_<case>`, for three instances of
/// one model (`qi` of 5, of 0.75 and without one) and with `qi` on the line of the model,
/// with `-s` and without: 15 for an instance with `qi = 5`, where the model has 6. An
/// initial value that reads a parameter of the model only does not make the parameter
/// follow. (The compiler of record, commit c024c366, ended with a panic for such a call.)
pub fn follows_function_variable() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [true, false] {
        let root_file =
            dir.join(format!("openvaf_param_dependence_follows_function_variable_{compact}.va"));
        std::fs::write(&root_file, FOLLOW_VARIABLE)?;
        let desc = module(compile_and_load_modules(&root_file, compact), "pjv");

        // for the simulator each is a parameter of the model, as its declaration says
        for param in desc.params() {
            let name = unsafe { osdi_str(*param.name) };
            let kind =
                if ["$mfactor", "qi"].contains(&name) { PARA_KIND_INST } else { PARA_KIND_MODEL };
            assert_eq!(param.flags & PARA_KIND_MASK, kind, "compact={compact}: {name}");
        }

        // the values for an instance with `qi` (on its line: `given`) of a model with `model_qi`
        let check = |model: &OsdiModel, model_qi: Option<f64>, qi: Option<f64>| -> Result<()> {
            let on_instance: Vec<_> = qi.iter().map(|&qi| ("qi", Real(qi))).collect();
            let (instance, _sim) = instance_with(model, &on_instance)?;
            let what = format!("compact={compact}, qi={qi:?} of a model with qi={model_qi:?}");
            let given = if qi.or(model_qi).is_some() { 1.0 } else { 2.0 };
            let qi = qi.or(model_qi).unwrap_or(2.0);
            for (case, expected) in [
                ("var", 3.0 * qi),
                ("var2", 3.0 + 2.0 * qi),
                ("given", 3.0 * given),
                ("blk", 3.0 * qi + 1.0),
                ("unused", 6.0),
            ] {
                for param in [format!("d_{case}"), format!("f_{case}")] {
                    let read = instance.real_opvar(model, desc.opvar_id(&format!("o_{param}")));
                    assert_eq!(read, expected, "{what}: {param}");
                    assert_real(&what, &instance, model, &param, expected);
                }
            }
            // of the model: one value, and none of the instance
            for param in ["d_model", "f_model"] {
                let read = instance.real_opvar(model, desc.opvar_id(&format!("o_{param}")));
                assert_eq!(read, 9.0, "{what}: {param}");
                assert_eq!(instance.real_param(model, desc.param_id(param)), None, "{what}");
            }
            Ok(())
        };
        let model = model_with(desc, &[])?;
        for qi in [Some(5.0), Some(0.75), None] {
            check(&model, None, qi)?;
        }
        // the model has what its own qi gives
        assert_eq!(model.real_param(desc.param_id("f_var")), 6.0, "compact={compact}");
        assert_eq!(model.real_param(desc.param_id("f_var2")), 7.0, "compact={compact}");
        let model = model_with(desc, &[("qi", Real(4.0))])?;
        for qi in [None, Some(7.0)] {
            check(&model, Some(4.0), qi)?;
        }

        // The ranges d_lim and f_lim, 0.5 from [0:qi): those of the instance
        for param in ["d_lim", "f_lim"] {
            for (lim, qi, expected) in [
                (None, None, false),
                (None, Some(4.0), false),
                (None, Some(0.25), true),
                (None, Some(0.5), true),
                (Some(2.5), Some(3.0), false),
                (Some(2.5), None, true),
                (Some(2.5), Some(2.5), true),
            ] {
                let given: Vec<_> = lim.iter().map(|&lim| (param, Real(lim))).collect();
                let model = model_with(desc, &given)?;
                let given: Vec<_> = qi.iter().map(|&qi| ("qi", Real(qi))).collect();
                let refused = match instance_with(&model, &given) {
                    Ok(_) => false,
                    Err(err) => {
                        let msg = format!("{err:?}");
                        let out_of_bounds =
                            format!("value supplied for parameter '{param}' is out of bounds");
                        assert!(msg.contains(&out_of_bounds), "compact={compact} {param}: {msg}");
                        true
                    }
                };
                assert_eq!(
                    refused, expected,
                    "compact={compact}: {param}={lim:?} on the model, qi={qi:?} on the instance"
                );
            }
        }
    }
    Ok(())
}

/// What a call of the set-up of a model or of an instance did
#[derive(Debug, Clone, PartialEq)]
struct SetUp {
    /// The flags that it returned (`EVAL_RET_FLAG_FATAL`, `_FINISH`, `_STOP`)
    flags: u32,
    /// The number of parameters that it reported out of their ranges
    out_of_range: u32,
    /// What it passed to `osdi_log`: the level and the text of each message
    log: Vec<(u32, String)>,
}

/// The parameters of a line as [`model_with`] and [`instance_with`] take them
fn reals<'a>(line: &[(&'a str, f64)]) -> Vec<(&'a str, Val)> {
    line.iter().map(|&(name, val)| (name, Real(val))).collect()
}

/// What one more set-up of `model` does
fn set_up_model(model: &OsdiModel) -> SetUp {
    let mut sim_params = OsdiSimParas {
        names: &mut ptr::null_mut(),
        vals: ptr::null_mut(),
        names_str: &mut ptr::null_mut(),
        vals_str: ptr::null_mut(),
    };
    let mut res = OsdiInitInfo { flags: 0, num_errors: 0, errors: ptr::null_mut(), entity_seed: 0 };
    record_log();
    model.descriptor.setup_model(
        b"foo\0".as_ptr() as *mut c_void,
        model.data,
        &mut sim_params,
        &mut res,
    );
    let log = take_log().into_iter().map(|msg| (msg.lvl, msg.msg)).collect();
    SetUp { flags: res.flags, out_of_range: res.num_errors, log }
}

/// A model of `desc` with `given` on its line, and what its set-up does
fn model_set_up(desc: &'static OsdiDescriptor, given: &[(&str, f64)]) -> (OsdiModel, SetUp) {
    let model = desc.new_model();
    for &(name, val) in given {
        model.set_real_param(desc.param_id(name), val);
    }
    let set_up = set_up_model(&model);
    (model, set_up)
}

/// What the set-up of a new instance of `model` with `given` on its line does
fn instance_set_up(model: &OsdiModel, given: &[(&str, f64)]) -> SetUp {
    let desc = model.descriptor;
    let instance = model.new_instance();
    for &(name, val) in given {
        instance.set_real_param(desc.param_id(name), val);
    }
    let mut sim_params = OsdiSimParas {
        names: &mut ptr::null_mut(),
        vals: ptr::null_mut(),
        names_str: &mut ptr::null_mut(),
        vals_str: ptr::null_mut(),
    };
    let mut res = OsdiInitInfo {
        flags: INIT_HIDDEN_STATE,
        num_errors: 0,
        errors: ptr::null_mut(),
        entity_seed: 0,
    };
    record_log();
    desc.setup_instance(
        b"foo\0".as_ptr() as *mut c_void,
        instance.data,
        model.data,
        300.0,
        desc.num_terminals,
        &mut sim_params,
        &mut res,
    );
    let log = take_log().into_iter().map(|msg| (msg.lvl, msg.msg)).collect();
    SetUp { flags: res.flags, out_of_range: res.num_errors, log }
}

/// The functions of [`fatal_places_source`]: `ffc` runs `$fatal` for a positive argument,
/// `ftw` is the same function without it
const FATAL_PLACE_FUNCTIONS: &str = r#"    analog function real ffc;
        input x;
        real x;
        begin
            if (x > 0.0)
                $fatal(0, "x is positive");
            ffc = x * 2.0;
        end
    endfunction
    analog function real ftw;
        input x;
        real x;
        ftw = x * 2.0;
    endfunction
"#;

/// The places of a call of `ffc` in [`fatal_places_source`]: the name of the place, the
/// parameter that is the argument of the call (`qi` of the instance or `q` of the model),
/// the declaration of `p` with the call, and its range twin: the function without
/// `$fatal` and a range that the values of a positive argument break.
///
/// `ii`, `im`: a parameter of the instance. `lf`, `lm`: a local parameter. `fd`, `fb`: a
/// parameter of the model that follows the instance, by its default value and by a bound.
/// These are kept with the instance. `mm`, `mb`: a parameter of the model that does not
/// follow, by its default value and by a bound.
const FATAL_PLACES: [(&str, &str, &str, &str); 8] = [
    (
        "ii",
        "qi",
        "(* type = \"instance\" *) parameter real p = ffc(qi);",
        "(* type = \"instance\" *) parameter real p = ftw(qi) from (-inf:0];",
    ),
    (
        "im",
        "q",
        "(* type = \"instance\" *) parameter real p = ffc(q);",
        "(* type = \"instance\" *) parameter real p = ftw(q) from (-inf:0];",
    ),
    ("lf", "qi", "localparam real p = ffc(qi);", "localparam real p = ftw(qi) from (-inf:0];"),
    ("lm", "q", "localparam real p = ffc(q);", "localparam real p = ftw(q) from (-inf:0];"),
    ("fd", "qi", "parameter real p = ffc(qi);", "parameter real p = ftw(qi) from (-inf:0];"),
    (
        "fb",
        "qi",
        "parameter real p = -1.0 from (-inf:ffc(qi) + 10.0);",
        "parameter real p = -1.0 from (-inf:-1.0 - ftw(qi)];",
    ),
    ("mm", "q", "parameter real p = ffc(q);", "parameter real p = ftw(q) from (-inf:0];"),
    (
        "mb",
        "q",
        "parameter real p = -1.0 from (-inf:ffc(q) + 10.0);",
        "parameter real p = -1.0 from (-inf:-1.0 - ftw(q)];",
    ),
];

/// The modules `<place>_<dn|dr>_<f|t>` for the places of [`FATAL_PLACES`]: `dn` with -1 as
/// the default value of the parameter that is the argument, `dr` with 1, which reaches
/// `$fatal`; `f` with the call of `ffc`, `t` with the range twin.
fn fatal_places_source() -> String {
    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (place, decides, fatal, twin) in FATAL_PLACES {
        for (dflt, default) in [("dn", "-1.0"), ("dr", "1.0")] {
            for (form, decl) in [("f", fatal), ("t", twin)] {
                let attr = if decides == "qi" { "(* type = \"instance\" *) " } else { "" };
                src += &format!(
                    "module {place}_{dflt}_{form}(a, b);\n    inout a, b;\n    electrical a, b;\n{FATAL_PLACE_FUNCTIONS}    {attr}parameter real {decides} = {default};\n    {decl}\n    (* desc = \"p\" *) real o_p;\n    analog begin\n        o_p = p;\n        I(a, b) <+ 1m * V(a, b);\n    end\nendmodule\n\n"
                );
            }
        }
    }
    src
}

/// How a set-up ends
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ends {
    /// It returns without a flag, an error or a message
    Well,
    /// With `$fatal` of the function `ffc`: the flag and the message
    Fatal,
    /// With the parameter `p` out of its range
    OutOfRange,
    /// With the local parameter `p` out of its range: a fatal message of its own
    LocalOutOfRange,
}

impl Ends {
    /// Whether `set_up` ended like this
    fn is(self, set_up: &SetUp) -> bool {
        let texts: Vec<&str> = set_up.log.iter().map(|(_, text)| text.as_str()).collect();
        match self {
            Ends::Well => set_up.flags == 0 && set_up.out_of_range == 0 && texts.is_empty(),
            Ends::Fatal => {
                set_up.flags == EVAL_RET_FLAG_FATAL
                    && set_up.out_of_range == 0
                    && texts == ["x is positive\n"]
            }
            Ends::OutOfRange => set_up.flags == 0 && set_up.out_of_range == 1 && texts.is_empty(),
            Ends::LocalOutOfRange => {
                set_up.flags == EVAL_RET_FLAG_FATAL
                    && set_up.out_of_range == 0
                    && texts == ["local parameter p is out of bounds\n"]
            }
        }
    }
}

/// For the module of `place` (`twin`: its range twin) whose deciding parameter is `default`
/// by default, a model with the line `model` and an instance with the line `instance`: how
/// the set-up of the model ends, how the set-up of the instance ends, and `p` as the
/// instance has it.
///
/// The argument of the call is `qi` as the instance has it (its line, else the line of the
/// model, else the default), or `q` of the model. `ffc(x)` is `2 x` and ends with `$fatal`
/// for `x > 0`; it is called for the default value where `p` is not given, and for a bound
/// in any case. The twin is refused where `p` (`2 x`, or what is given) is above 0, in a
/// bound where `x > 0`. A parameter that is kept with the instance is worked out, and
/// refused, by the set-up of the instance and never by that of the model; one of the model
/// by the set-up of the model. A local parameter that reads the model only (`lm`) has one
/// value for the model and all its instances: its `$fatal` ends the set-up of the model
/// too, which is not what its range twin does.
fn fatal_place_expected(
    place: &str,
    twin: bool,
    default: f64,
    model: &[(&str, f64)],
    instance: &[(&str, f64)],
) -> (Ends, Ends, f64) {
    let find = |set: &[(&str, f64)], name: &str| set.iter().find(|it| it.0 == name).map(|it| it.1);
    let local = matches!(place, "lf" | "lm");
    let bound = matches!(place, "fb" | "mb");
    let refuses = match (twin, local) {
        (false, _) => Ends::Fatal,
        (true, true) => Ends::LocalOutOfRange,
        (true, false) => Ends::OutOfRange,
    };
    let given = match place {
        "ii" | "im" => find(instance, "p").or(find(model, "p")),
        "fd" | "mm" => find(model, "p"),
        _ => None,
    };
    let (of_model, of_instance) = match place {
        "ii" | "lf" | "fd" | "fb" => {
            let of_model = find(model, "qi").unwrap_or(default);
            (of_model, find(instance, "qi").unwrap_or(of_model))
        }
        _ => {
            let q = find(model, "q").unwrap_or(default);
            (q, q)
        }
    };
    let value = |arg: f64| if bound { -1.0 } else { given.unwrap_or(2.0 * arg) };
    let refused = |arg: f64| match (twin, bound) {
        (false, false) => given.is_none() && arg > 0.0,
        (true, false) => value(arg) > 0.0,
        (_, true) => arg > 0.0,
    };
    if matches!(place, "mm" | "mb") {
        let ends = if refused(of_model) { refuses } else { Ends::Well };
        (ends, Ends::Well, value(of_model))
    } else if place == "lm" && !twin {
        // one value for the model and all its instances: both set-ups work it out
        let ends = if refused(of_model) { refuses } else { Ends::Well };
        (ends, ends, value(of_model))
    } else {
        let ends = if refused(of_instance) { refuses } else { Ends::Well };
        (Ends::Well, ends, value(of_instance))
    }
}

/// `$fatal` counts as the range does. A `$fatal` that is reached while a value is worked
/// out that is kept with the instance (a parameter of the instance, a local parameter, a
/// parameter of the model that follows the instance: its default value and the bounds of
/// its range) ends the set-up of the instance that works it out, and only that: the set-up
/// of the model does not end with it, prints nothing and sets no flag, whatever the line of
/// the model has, so that a netlist in which no instance reaches the `$fatal` runs. In a
/// parameter of the model that does not follow, the set-up of the model ends with it, and
/// so it does in a local parameter that reads parameters of the model only (`lm`): what
/// reads that one where the model is set up reads one value
/// ([`const_function_fatal_local`]).
///
/// Each place of [`FATAL_PLACES`] beside its range twin, with a default value of the
/// argument that reaches `$fatal` and with one that does not: the line of the model empty,
/// with a value that reaches it and with one that does not, and with `p` itself; for each
/// instances without the argument and with three values of it. The set-up that refuses the
/// twin is the set-up that ends with `$fatal`, and no other one does, but for `lm`
/// ([`fatal_place_expected`]). With `-s` and without. (Before, the set-up of the model
/// ended with `$fatal` as well where the model's own value of the argument reached it; the
/// compiler of record, commit c024c366, ended with a panic for each of the `f` modules
/// that are kept with the instance.)
pub fn const_function_fatal_places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    let mut count = 0;
    for compact in [true, false] {
        let root_file = dir.join(format!("openvaf_param_const_function_fatal_places_{compact}.va"));
        std::fs::write(&root_file, fatal_places_source())?;
        let libs = compile_and_load_modules(&root_file, compact);
        for (place, decides, _, _) in FATAL_PLACES {
            let mut models: Vec<Vec<(&str, f64)>> =
                vec![vec![], vec![(decides, 3.0)], vec![(decides, -2.0)]];
            let mut instances: Vec<Vec<(&str, f64)>> = match decides {
                "qi" => vec![vec![], vec![("qi", 3.0)], vec![("qi", -3.0)], vec![("qi", 0.5)]],
                _ => vec![vec![]],
            };
            if matches!(place, "ii" | "im" | "fd" | "mm") {
                models.push(vec![("p", -5.0)]);
                models.push(vec![(decides, 3.0), ("p", -5.0)]);
            }
            if matches!(place, "ii" | "im") {
                instances.push(vec![("p", -5.0)]);
            }
            if place == "ii" {
                instances.push(vec![("qi", 3.0), ("p", -5.0)]);
            }
            for (dflt, default) in [("dn", -1.0), ("dr", 1.0)] {
                for (form, twin) in [("f", false), ("t", true)] {
                    let name = format!("{place}_{dflt}_{form}");
                    let desc = module(libs, &name);
                    for on_model in &models {
                        let what = format!("compact={compact} {name} model {on_model:?}");
                        let (model, set_up) = model_set_up(desc, on_model);
                        let (ends, _, _) =
                            fatal_place_expected(place, twin, default, on_model, &[]);
                        count += 1;
                        if !ends.is(&set_up) {
                            wrong.push(format!(
                                "{what}: expected {ends:?}, the set-up of the model: {set_up:?}"
                            ));
                        }
                        if ends != Ends::Well || set_up.flags != 0 || set_up.out_of_range != 0 {
                            // no simulator sets up an instance of such a model
                            continue;
                        }
                        for on_instance in &instances {
                            let what = format!("{what} instance {on_instance:?}");
                            let (_, ends, value) =
                                fatal_place_expected(place, twin, default, on_model, on_instance);
                            let set_up = instance_set_up(&model, on_instance);
                            count += 1;
                            if !ends.is(&set_up) {
                                wrong.push(format!("{what}: expected {ends:?}, the set-up of the instance: {set_up:?}"));
                                continue;
                            }
                            if ends != Ends::Well {
                                continue;
                            }
                            let (instance, _sim) = instance_with(&model, &reals(on_instance))?;
                            let read = instance.real_opvar(&model, desc.opvar_id("o_p"));
                            count += 1;
                            if read != value {
                                wrong.push(format!("{what}: p is {read}, expected {value}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
    Ok(())
}

/// A model line, and for each line of an instance the output variables as its evaluation
/// has them; `None` where the set-up of the instance ends with `$fatal`
type ReviewSet = (
    &'static [(&'static str, f64)],
    &'static [(&'static [(&'static str, f64)], Option<&'static [(&'static str, f64)]>)],
);

/// Seven sources of the review of the stage before (its x20 to x23, c13, h11 and x03) with
/// its expectations: the name, the default value of `qi`, the declarations behind it, the
/// parameters that have an output variable `o_<name>`, and the sets. `ffc` is that of
/// [`FATAL_PLACE_FUNCTIONS`]. In every set the set-up of the model returns no fatal flag.
const FATAL_REVIEW: [(&str, &str, &str, &[&str], &[ReviewSet]); 7] = [
    (
        "x20",
        "-1.0",
        "(* type = \"instance\" *) parameter real pii = ffc(qi);",
        &["pii"],
        &[
            (&[], &[(&[], Some(&[("o_pii", -2.0)])), (&[("qi", -3.0)], Some(&[("o_pii", -6.0)]))]),
            (
                &[("qi", 3.0)],
                &[
                    (&[("qi", -1.0)], Some(&[("o_pii", -2.0)])),
                    (&[("qi", -2.0)], Some(&[("o_pii", -4.0)])),
                ],
            ),
            (&[("qi", 3.0)], &[(&[], None), (&[("qi", -2.0)], Some(&[("o_pii", -4.0)]))]),
        ],
    ),
    (
        "x21",
        "-1.0",
        "localparam real pli = ffc(qi);",
        &["pli"],
        &[
            (&[], &[(&[], Some(&[("o_pli", -2.0)])), (&[("qi", -3.0)], Some(&[("o_pli", -6.0)]))]),
            (
                &[("qi", 3.0)],
                &[
                    (&[("qi", -1.0)], Some(&[("o_pli", -2.0)])),
                    (&[("qi", -2.0)], Some(&[("o_pli", -4.0)])),
                ],
            ),
            (&[("qi", 3.0)], &[(&[], None), (&[("qi", -2.0)], Some(&[("o_pli", -4.0)]))]),
        ],
    ),
    (
        "x22",
        "-1.0",
        "parameter real pf = ffc(qi);",
        &["pf"],
        &[
            (&[], &[(&[], Some(&[("o_pf", -2.0)])), (&[("qi", -3.0)], Some(&[("o_pf", -6.0)]))]),
            (
                &[("qi", 3.0)],
                &[
                    (&[("qi", -1.0)], Some(&[("o_pf", -2.0)])),
                    (&[("qi", -2.0)], Some(&[("o_pf", -4.0)])),
                ],
            ),
            (&[("qi", 3.0)], &[(&[], None), (&[("qi", -2.0)], Some(&[("o_pf", -4.0)]))]),
        ],
    ),
    (
        "x23",
        "-1.0",
        "parameter real pb = -1.0 from (-inf:ffc(qi) + 10.0);",
        &["pb"],
        &[
            (&[], &[(&[], Some(&[("o_pb", -1.0)])), (&[("qi", -3.0)], Some(&[("o_pb", -1.0)]))]),
            (
                &[("qi", 3.0)],
                &[
                    (&[("qi", -1.0)], Some(&[("o_pb", -1.0)])),
                    (&[("qi", -2.0)], Some(&[("o_pb", -1.0)])),
                ],
            ),
            (&[("qi", 3.0)], &[(&[], None), (&[("qi", -2.0)], Some(&[("o_pb", -1.0)]))]),
        ],
    ),
    (
        "c13",
        "-1.0",
        "parameter real p = ffc(qi);",
        &["p"],
        &[
            (&[], &[(&[], Some(&[("o_p", -2.0)])), (&[("qi", -3.0)], Some(&[("o_p", -6.0)]))]),
            (&[], &[(&[("qi", 3.0)], None), (&[], Some(&[("o_p", -2.0)]))]),
            (&[("qi", 3.0)], &[(&[], None), (&[("qi", -1.0)], Some(&[("o_p", -2.0)]))]),
        ],
    ),
    (
        "h11",
        "1.0",
        "parameter real p = ffc(qi);",
        &["p"],
        &[
            (
                &[],
                &[
                    (&[("qi", -1.0)], Some(&[("o_p", -2.0)])),
                    (&[("qi", -3.0)], Some(&[("o_p", -6.0)])),
                ],
            ),
            (&[], &[(&[], None), (&[("qi", -3.0)], Some(&[("o_p", -6.0)]))]),
        ],
    ),
    (
        "x03",
        "-1.0",
        "(* type = \"instance\" *) parameter real pii = ffc(qi);\n    localparam real pli = ffc(qi);",
        &["pii", "pli"],
        &[
            (
                &[],
                &[
                    (&[], Some(&[("o_pii", -2.0), ("o_pli", -2.0)])),
                    (&[("qi", -3.0)], Some(&[("o_pii", -6.0), ("o_pli", -6.0)])),
                ],
            ),
            (&[], &[(&[("qi", 3.0)], None), (&[], Some(&[("o_pii", -2.0)]))]),
            (
                &[("qi", 3.0)],
                &[(&[("qi", -1.0)], Some(&[("o_pii", -2.0), ("o_pli", -2.0)])), (&[], None)],
            ),
        ],
    ),
];

/// The sources of [`FATAL_REVIEW`] with the expectations that the review wrote for them: an
/// instance that gives `qi <= 0` reaches no `$fatal`, whatever the line of the model has
/// for `qi` and whatever its default value is; the set-up of an instance that works with a
/// positive `qi` ends with it; the set-up of the model never does. With `-s` and without.
pub fn const_function_fatal_review() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (name, default, decls, params, _) in FATAL_REVIEW {
        let vars: String =
            params.iter().map(|p| format!("    (* desc = \"{p}\" *) real o_{p};\n")).collect();
        let reads: String = params.iter().map(|p| format!("        o_{p} = {p};\n")).collect();
        src += &format!(
            "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n{FATAL_PLACE_FUNCTIONS}    (* type = \"instance\" *) parameter real qi = {default};\n    {decls}\n{vars}    analog begin\n{reads}        I(a, b) <+ 1m * V(a, b);\n    end\nendmodule\n\n"
        );
    }
    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    let mut count = 0;
    for compact in [true, false] {
        let root_file = dir.join(format!("openvaf_param_const_function_fatal_review_{compact}.va"));
        std::fs::write(&root_file, &src)?;
        let libs = compile_and_load_modules(&root_file, compact);
        for (name, _, _, _, sets) in FATAL_REVIEW {
            let desc = module(libs, name);
            for (n, (on_model, instances)) in sets.iter().enumerate() {
                let what = format!("compact={compact} {name} set {n}");
                let (model, set_up) = model_set_up(desc, on_model);
                count += 1;
                if !Ends::Well.is(&set_up) {
                    wrong.push(format!("{what}: the set-up of the model: {set_up:?}"));
                    continue;
                }
                for (on_instance, outputs) in instances.iter() {
                    let what = format!("{what} instance {on_instance:?}");
                    let set_up = instance_set_up(&model, on_instance);
                    let ends = if outputs.is_some() { Ends::Well } else { Ends::Fatal };
                    count += 1;
                    if !ends.is(&set_up) {
                        wrong.push(format!(
                            "{what}: expected {ends:?}, the set-up of the instance: {set_up:?}"
                        ));
                        continue;
                    }
                    let Some(outputs) = outputs else { continue };
                    let (instance, _sim) = instance_with(&model, &reals(on_instance))?;
                    for &(output, value) in outputs.iter() {
                        let read = instance.real_opvar(&model, desc.opvar_id(output));
                        count += 1;
                        if read != value {
                            wrong.push(format!("{what}: {output} is {read}, expected {value}"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as the review expected:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    Ok(())
}

/// The module `pstop`: parameters of the model that follow the instance, a real, an
/// integer and a string, and a parameter of the instance, whose functions run `$fatal`
/// for a positive `qi`; `fstop` in a loop that only `$fatal` leaves before two thousand
/// million passes. `pr2` and `pcmp` read two of them.
const FATAL_STOP: &str = r#"`include "disciplines.vams"
module pstop(a, b);
    inout a, b;
    electrical a, b;
    (* type = "instance" *) parameter real qi = -1.0;
    analog function real fstop;
        input x;
        real x;
        integer i, n;
        real s;
        begin
            s = 0.0;
            n = (x > 0.0) ? 2000000000 : 3;
            for (i = 0; i < n; i = i + 1) begin
                if (i > 2)
                    $fatal(0, "pass %d", i);
                s = s + x;
            end
            fstop = s;
        end
    endfunction
    analog function integer fint;
        input x;
        real x;
        begin
            if (x > 0.0)
                $fatal(0, "an integer");
            fint = 7;
        end
    endfunction
    analog function string fstr;
        input x;
        real x;
        begin
            if (x > 0.0)
                $fatal(0, "a string");
            fstr = "seven";
        end
    endfunction
    parameter real pr = fstop(qi);
    parameter integer pn = fint(qi);
    parameter string ps = fstr(qi);
    parameter real pr2 = 10.0 + pr;
    parameter real pcmp = (ps == "seven") ? 1.0 : 2.0;
    (* type = "instance" *) parameter real pir = fstop(qi) + 100.0;
    parameter real pbd = 4.0 from (-inf:fstop(qi) + 100.0);
    (* desc = "pr" *) real o_pr;
    (* desc = "pn" *) integer o_pn;
    (* desc = "ps" *) string o_ps;
    (* desc = "pr2" *) real o_pr2;
    (* desc = "pcmp" *) real o_pcmp;
    (* desc = "pir" *) real o_pir;
    analog begin
        o_pr = pr;
        o_pn = pn;
        o_ps = ps;
        o_pr2 = pr2;
        o_pcmp = pcmp;
        o_pir = pir;
        I(a, b) <+ 1m * V(a, b);
    end
endmodule
"#;

/// Where the model is set up, the working out of a value that is kept with the instance
/// stops at a `$fatal`: the statements behind it do not run, and a loop that only `$fatal`
/// leaves does not go on. The model's own copy of such a value is then zero, for a string
/// the empty string, in a new model and in one that was set up before with other values;
/// what reads it where the model is set up is not worked out either and is zero as well
/// (`pr2`, `pcmp`; [`const_function_stopped`]. Before, it was worked out from the zero: 10
/// and 2). So it is where a bound reaches the
/// `$fatal` (`pbd`), unless the parameter is given: a value that is given stays. The
/// set-up of the model returns no flag and prints nothing; an instance with a `qi` of its
/// own that reaches no `$fatal` has its values, and the set-up of one that works with the
/// `qi` of the model ends with the first `$fatal`. With `-s` and without.
pub fn const_function_fatal_stops() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [true, false] {
        let root_file = dir.join(format!("openvaf_param_const_function_fatal_stops_{compact}.va"));
        std::fs::write(&root_file, FATAL_STOP)?;
        let desc = module(compile_and_load_modules(&root_file, compact), "pstop");
        let id = |name: &str| desc.param_id(name);
        // what the model has for pr, pn, ps, pr2, pcmp and pir
        let copies = |model: &OsdiModel| {
            (
                [model.real_param(id("pr")), model.real_param(id("pr2"))],
                model.int_param(id("pn")),
                model.str_param(id("ps")),
                [model.real_param(id("pcmp")), model.real_param(id("pir"))],
            )
        };
        // what an instance has for them
        let outputs = |model: &OsdiModel, on_instance: &[(&str, f64)]| -> Result<_> {
            let (instance, _sim) = instance_with(model, &reals(on_instance))?;
            let real = |name: &str| instance.real_opvar(model, desc.opvar_id(name));
            Ok((
                [real("o_pr"), real("o_pr2")],
                instance.int_opvar(model, desc.opvar_id("o_pn")),
                instance.str_opvar(model, desc.opvar_id("o_ps")),
                [real("o_pcmp"), real("o_pir")],
            ))
        };

        // a qi that reaches no $fatal: three passes of the loop
        let (model, set_up) = model_set_up(desc, &[]);
        assert!(Ends::Well.is(&set_up), "compact={compact}: {set_up:?}");
        let expected = ([-3.0, 7.0], 7, "seven", [1.0, 97.0]);
        assert_eq!(copies(&model), expected, "compact={compact}: the model");
        assert_eq!(model.real_param(id("pbd")), 4.0, "compact={compact}: the model");
        assert_eq!(outputs(&model, &[])?, expected, "compact={compact}: an instance");

        // the same model with a qi that reaches it: every copy is zero or empty
        model.set_real_param(id("qi"), 3.0);
        let set_up = set_up_model(&model);
        assert!(Ends::Well.is(&set_up), "compact={compact}: qi=3 on the model: {set_up:?}");
        let stopped = ([0.0, 0.0], 0, "", [0.0, 0.0]);
        assert_eq!(copies(&model), stopped, "compact={compact}: the model, set up again");
        assert_eq!(model.real_param(id("pbd")), 0.0, "compact={compact}: set up again");
        // and a new model
        let (model, set_up) = model_set_up(desc, &[("qi", 3.0)]);
        assert!(Ends::Well.is(&set_up), "compact={compact}: qi=3 on the model: {set_up:?}");
        assert_eq!(copies(&model), stopped, "compact={compact}: a new model");
        assert_eq!(model.real_param(id("pbd")), 0.0, "compact={compact}: a new model");
        // a value that is given stays where its bound reaches $fatal
        let (given, set_up) = model_set_up(desc, &[("qi", 3.0), ("pbd", 5.0)]);
        assert!(Ends::Well.is(&set_up), "compact={compact}: qi=3 pbd=5: {set_up:?}");
        assert_eq!(copies(&given), stopped, "compact={compact}: pbd given");
        assert_eq!(given.real_param(id("pbd")), 5.0, "compact={compact}: pbd given");
        assert_eq!(
            outputs(&model, &[("qi", -2.0)])?,
            ([-6.0, 4.0], 7, "seven", [1.0, 94.0]),
            "compact={compact}: an instance with qi=-2 of a model with qi=3"
        );
        // an instance that works with the qi of the model, or with a positive one of its own
        let lines: [&[(&str, f64)]; 2] = [&[], &[("qi", 0.25)]];
        for on_instance in lines {
            let set_up = instance_set_up(&model, on_instance);
            assert_eq!(
                (set_up.flags, set_up.out_of_range, &set_up.log[..]),
                (EVAL_RET_FLAG_FATAL, 0, &[(LOG_LVL_FATAL, "pass 3\n".to_owned())][..]),
                "compact={compact}: the set-up of an instance {on_instance:?}"
            );
        }
    }
    Ok(())
}

/// The system tasks of [`const_function_tasks`] beside `$fatal`: the name, the statement,
/// and what a set-up that runs it returns and logs for an argument of 3
const TASKS: [(&str, &str, u32, Option<(u32, &str)>); 8] = [
    ("strobe", "$strobe(\"T x is %g\", x);", 0, Some((LOG_LVL_DISPLAY, "T x is 3\n"))),
    ("display", "$display(\"T x is %g\", x);", 0, Some((LOG_LVL_DISPLAY, "T x is 3\n"))),
    ("write", "$write(\"T x is %g\", x);", 0, Some((LOG_LVL_DISPLAY, "T x is 3"))),
    ("warning", "$warning(\"T x is %g\", x);", 0, Some((LOG_LVL_WARN, "T x is 3\n"))),
    ("error", "$error(\"T x is %g\", x);", 0, Some((LOG_LVL_ERR, "T x is 3\n"))),
    ("info", "$info(\"T x is %g\", x);", 0, Some((LOG_LVL_INFO, "T x is 3\n"))),
    ("finish", "$finish;", EVAL_RET_FLAG_FINISH, None),
    ("stop", "$stop;", EVAL_RET_FLAG_STOP, None),
];

/// The places of a call of the function with the task: the name, whether the parameter is
/// kept with the instance, whether `qi` of the instance is the argument (else `q` of the
/// model), and the declaration
const TASK_PLACES: [(&str, bool, bool, &str); 7] = [
    ("ii", true, true, "(* type = \"instance\" *) parameter real p = ft(qi);"),
    ("lf", true, true, "localparam real p = ft(qi);"),
    ("fd", true, true, "parameter real p = ft(qi);"),
    ("fb", true, true, "parameter real p = -1.0 from (-inf:ft(qi) + 10.0);"),
    ("im", true, false, "(* type = \"instance\" *) parameter real p = ft(q);"),
    ("mm", false, false, "parameter real p = ft(q);"),
    // a local parameter that reads the model only: both set-ups work it out
    ("lm", true, false, "localparam real p = ft(q);"),
];

/// The other system tasks go the way of `$fatal`: `$strobe`, `$display`, `$write`,
/// `$warning`, `$error`, `$info`, `$finish` and `$stop` in a function that the value or a
/// bound of a parameter calls. For a parameter that is kept with the instance the set-up
/// of each instance that reaches the task prints the message once, or returns the flag of
/// `$finish` or `$stop`, and the set-up of the model does neither, whatever its line has.
/// For a parameter of the model that does not follow, the set-up of the model does and
/// that of an instance does not. For a local parameter that reads the model only (`lm`)
/// both do, as the compiler of record has it: the set-up of the model works out what the
/// parameters of the model read, the set-up of each instance what the instance has. The
/// value is that of the function in each case: the task ends nothing. With `-s` and
/// without. (Before, the set-up of the model printed and flagged as well, for its own
/// value of the argument.)
pub fn const_function_tasks() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (task, stmt, _, _) in TASKS {
        for (place, _, _, decl) in TASK_PLACES {
            src += &format!(
                "module tk_{task}_{place}(a, b);\n    inout a, b;\n    electrical a, b;\n    analog function real ft;\n        input x;\n        real x;\n        begin\n            if (x > 0.0)\n                {stmt}\n            ft = x * 2.0;\n        end\n    endfunction\n    parameter real q = -1.0;\n    (* type = \"instance\" *) parameter real qi = -1.0;\n    {decl}\n    (* desc = \"p\" *) real o_p;\n    analog begin\n        o_p = p;\n        I(a, b) <+ 1m * V(a, b);\n    end\nendmodule\n\n"
            );
        }
    }
    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    let mut count = 0;
    for compact in [true, false] {
        let root_file = dir.join(format!("openvaf_param_const_function_tasks_{compact}.va"));
        std::fs::write(&root_file, &src)?;
        let libs = compile_and_load_modules(&root_file, compact);
        for (task, _, flag, message) in TASKS {
            // what a set-up does that runs the task, and one that does not
            let runs = SetUp {
                flags: flag,
                out_of_range: 0,
                log: message.iter().map(|&(lvl, text)| (lvl, text.to_owned())).collect(),
            };
            let quiet = SetUp { flags: 0, out_of_range: 0, log: Vec::new() };
            for (place, of_instance, by_qi, _) in TASK_PLACES {
                let desc = module(libs, &format!("tk_{task}_{place}"));
                let decides = if by_qi { "qi" } else { "q" };
                let models: [&[(&str, f64)]; 2] = [&[], &[(decides, 3.0)]];
                for on_model in models {
                    let what = format!("compact={compact} tk_{task}_{place} model {on_model:?}");
                    let (model, set_up) = model_set_up(desc, on_model);
                    let of_model = on_model.first().map_or(-1.0, |it| it.1);
                    let by_model = !of_instance || place == "lm";
                    let expected = if by_model && of_model > 0.0 { &runs } else { &quiet };
                    count += 1;
                    if set_up != *expected {
                        wrong.push(format!("{what}: the set-up of the model: {set_up:?}"));
                    }
                    let lines: &[&[(&str, f64)]] =
                        if by_qi { &[&[], &[("qi", 3.0)], &[("qi", -3.0)]] } else { &[&[]] };
                    for on_instance in lines {
                        let what = format!("{what} instance {on_instance:?}");
                        let arg = on_instance.first().map_or(of_model, |it| it.1);
                        let set_up = instance_set_up(&model, on_instance);
                        let expected = if of_instance && arg > 0.0 { &runs } else { &quiet };
                        count += 1;
                        if set_up != *expected {
                            wrong.push(format!("{what}: the set-up of the instance: {set_up:?}"));
                        }
                        let (instance, _sim) = instance_with(&model, &reals(on_instance))?;
                        let read = instance.real_opvar(&model, desc.opvar_id("o_p"));
                        let value = if place == "fb" { -1.0 } else { 2.0 * arg };
                        count += 1;
                        if read != value {
                            wrong.push(format!("{what}: p is {read}, expected {value}"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
    Ok(())
}

/// The modules of [`const_function_fatal_default`]. `need` always runs `$fatal`; in the
/// twins (`_t`) it runs it under a condition that is always true and that a parameter
/// decides, so that the compiler does not know. `pneed`: a parameter of the model, with a
/// parameter in front of it and two behind it. `pneed_i`: a parameter of the instance.
/// `pneed_f`: a parameter of the model that follows the instance. `pneed_a`: an element of
/// an array. `ploop`: `$fatal` in the seventh pass of a loop of ten, which the compiler
/// does not see.
fn fatal_default_source() -> String {
    let mut src = String::from("`include \"disciplines.vams\"\n");
    let modules = [
        ("pneed", "parameter real p = need(1.0);"),
        ("pneed_i", "(* type = \"instance\" *) parameter real p = need(1.0);"),
        ("pneed_f", "parameter real p = qi + need(1.0);"),
    ];
    for (name, decl) in modules {
        for (twin, condition) in [("", ""), ("_t", "if (sure > 0.0)\n                ")] {
            src += &format!(
                "module {name}{twin}(a, b);\n    inout a, b;\n    electrical a, b;\n    parameter real sure = 1.0;\n    parameter real before = 2.0;\n    (* type = \"instance\" *) parameter real qi = 1.0;\n    analog function real need;\n        input x;\n        real x;\n        begin\n            {condition}$fatal(0, \"p is not given\");\n            need = x;\n        end\n    endfunction\n    {decl}\n    parameter real after = 3.0 * before;\n    parameter real twice = 2.0 * p;\n    (* desc = \"p\" *) real o_p;\n    (* desc = \"after\" *) real o_after;\n    (* desc = \"twice\" *) real o_twice;\n    analog begin\n        o_p = p;\n        o_after = after;\n        o_twice = twice;\n        I(a, b) <+ 1m * V(a, b);\n    end\nendmodule\n\n"
            );
        }
    }
    src += r#"module pneed_a(a, b);
    inout a, b;
    electrical a, b;
    analog function real need;
        input x;
        real x;
        begin
            $fatal(0, "arr is not given");
            need = x;
        end
    endfunction
    parameter real arr[0:1] = '{1.0, need(1.0)};
    (* desc = "arr[1]" *) real o_arr1;
    analog begin
        o_arr1 = arr[1];
        I(a, b) <+ 1m * V(a, b);
    end
endmodule

module ploop(a, b);
    inout a, b;
    electrical a, b;
    analog function real fl;
        input n;
        integer n;
        integer i;
        real s;
        begin
            s = 0.0;
            for (i = 0; i < n; i = i + 1) begin
                if (i > 5)
                    $fatal(0, "too many passes");
                s = s + i;
            end
            fl = s;
        end
    endfunction
    parameter real p = fl(10);
    (* desc = "p" *) real o_p;
    analog begin
        o_p = p;
        I(a, b) <+ 1m * V(a, b);
    end
endmodule
"#;
    src
}

/// A default value that always runs `$fatal` compiles: the parameter has to be given. The
/// set-up that works the default value out ends with the fatal error where the parameter
/// is not given, and does not where it is: the set-up of the model for a parameter of the
/// model that does not follow (`pneed`, and an element of an array, `pneed_a`), the set-up
/// of the instance, and not that of the model, for a parameter of the instance (`pneed_i`)
/// and for one that follows the instance (`pneed_f`). Each module does what its twin does
/// whose `$fatal` stands under a condition that a parameter makes true: the same flags and
/// messages, and the same values of the other parameters, in the model and in an instance.
/// (Before, such a default value was the error "always runs $fatal" of the compilation;
/// the compiler of record, commit c024c366, ended with a panic.)
///
/// A `$fatal` behind a loop is not seen by the compiler (`ploop`): the source compiles and
/// the set-up ends with the fatal error where the parameter is not given, as before.
///
/// With `-s` and without. A bound that always runs `$fatal` and a loop that is never left
/// stay errors: [`const_function_fatal`] and the test `cli::fatal_in_param`.
pub fn const_function_fatal_default() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let fatal = |text: &str| SetUp {
        flags: EVAL_RET_FLAG_FATAL,
        out_of_range: 0,
        log: vec![(LOG_LVL_FATAL, text.to_owned())],
    };
    let well = SetUp { flags: 0, out_of_range: 0, log: Vec::new() };
    let need = fatal("p is not given\n");
    for compact in [true, false] {
        let root_file =
            dir.join(format!("openvaf_param_const_function_fatal_default_{compact}.va"));
        std::fs::write(&root_file, fatal_default_source())?;
        let libs = compile_and_load_modules(&root_file, compact);
        // the model's values of the parameters of a module and of its twin
        let values = |model: &OsdiModel, names: &[&str]| -> Vec<f64> {
            names.iter().map(|name| model.real_param(model.descriptor.param_id(name))).collect()
        };
        let outputs = |model: &OsdiModel, on_instance: &[(&str, f64)]| -> Result<[f64; 3]> {
            let (instance, _sim) = instance_with(model, &reals(on_instance))?;
            let desc = model.descriptor;
            Ok(["o_p", "o_after", "o_twice"]
                .map(|name| instance.real_opvar(model, desc.opvar_id(name))))
        };

        // a parameter of the model: the set-up of the model
        for name in ["pneed", "pneed_t"] {
            let desc = module(libs, name);
            let what = format!("compact={compact} {name}");
            let (model, set_up) = model_set_up(desc, &[]);
            assert_eq!(set_up, need, "{what}: p is not given");
            // what stands in front of p has its value, p and what stands behind it none
            let all = ["before", "p", "after", "twice"];
            assert_eq!(values(&model, &all), [2.0, 0.0, 0.0, 0.0], "{what}: p is not given");
            let (model, set_up) = model_set_up(desc, &[("p", 5.0)]);
            assert_eq!(set_up, well, "{what}: p=5");
            assert_eq!(values(&model, &all), [2.0, 5.0, 6.0, 10.0], "{what}: p=5");
            assert_eq!(outputs(&model, &[])?, [5.0, 6.0, 10.0], "{what}: p=5");
            let (model, set_up) = model_set_up(desc, &[("before", 4.0), ("p", -1.0)]);
            assert_eq!(set_up, well, "{what}: before=4 p=-1");
            assert_eq!(values(&model, &all), [4.0, -1.0, 12.0, -2.0], "{what}: before=4 p=-1");
        }

        // a parameter of the instance, and one that follows the instance: the set-up of
        // the instance
        for name in ["pneed_i", "pneed_i_t", "pneed_f", "pneed_f_t"] {
            let desc = module(libs, name);
            let what = format!("compact={compact} {name}");
            let (model, set_up) = model_set_up(desc, &[]);
            assert_eq!(set_up, well, "{what}: the model, p is not given");
            assert_eq!(values(&model, &["before", "after"]), [2.0, 6.0], "{what}");
            let on_instance: [&[(&str, f64)]; 2] = [&[], &[("qi", 4.0)]];
            for on_instance in on_instance {
                let set_up = instance_set_up(&model, on_instance);
                assert_eq!(set_up, need, "{what}: an instance {on_instance:?}, p is not given");
            }
            let (model, set_up) = model_set_up(desc, &[("p", 5.0)]);
            assert_eq!(set_up, well, "{what}: the model, p=5");
            for on_instance in on_instance {
                assert_eq!(
                    instance_set_up(&model, on_instance),
                    well,
                    "{what}: p=5 {on_instance:?}"
                );
                assert_eq!(outputs(&model, on_instance)?, [5.0, 6.0, 10.0], "{what}: p=5");
            }
            if name.starts_with("pneed_i") {
                // on the line of the instance
                let (model, _) = model_set_up(desc, &[]);
                assert_eq!(instance_set_up(&model, &[("p", 6.0)]), well, "{what}: p=6");
                assert_eq!(outputs(&model, &[("p", 6.0)])?, [6.0, 6.0, 12.0], "{what}: p=6");
                assert_eq!(instance_set_up(&model, &[]), need, "{what}: beside it");
            }
        }

        // an element of an array
        let desc = module(libs, "pneed_a");
        let model = desc.new_model();
        assert_eq!(set_up_model(&model), fatal("arr is not given\n"), "compact={compact}: arr");
        let model = desc.new_model();
        model.set_real_array_param(desc.param_id("arr"), &[8.0, 9.0]);
        assert_eq!(set_up_model(&model), well, "compact={compact}: arr is given");
        let (instance, _sim) = instance_with(&model, &[])?;
        let read = instance.real_opvar(&model, desc.opvar_id("o_arr1"));
        assert_eq!(read, 9.0, "compact={compact}: arr[1]");

        // behind a loop
        let desc = module(libs, "ploop");
        let (_, set_up) = model_set_up(desc, &[]);
        assert_eq!(set_up, fatal("too many passes\n"), "compact={compact}: ploop");
        let (model, set_up) = model_set_up(desc, &[("p", 5.0)]);
        assert_eq!(set_up, well, "compact={compact}: ploop, p=5");
        let (instance, _sim) = instance_with(&model, &[])?;
        let read = instance.real_opvar(&model, desc.opvar_id("o_p"));
        assert_eq!(read, 5.0, "compact={compact}: ploop, p=5");
    }
    Ok(())
}

/// The functions of [`fatal_local_source`]. `fchk`, `fint` and `fstr` run `$fatal` for an
/// argument above 5, with `fatal`; in the range twins they do not. `fpos` runs it for an
/// argument that is not positive.
fn fatal_local_functions(fatal: bool) -> String {
    let stop = if fatal {
        "            if (x > 5.0)\n                $fatal(0, \"fchk %g\", x);\n"
    } else {
        ""
    };
    format!(
        "    analog function real fchk;\n        input x;\n        real x;\n        begin\n{stop}            fchk = 2.0 * x;\n        end\n    endfunction\n    analog function integer fint;\n        input x;\n        real x;\n        begin\n{stop}            fint = 2.0 * x;\n        end\n    endfunction\n    analog function string fstr;\n        input x;\n        real x;\n        begin\n{stop}            fstr = \"seven\";\n        end\n    endfunction\n    analog function real fpos;\n        input x;\n        real x;\n        begin\n            if (x <= 0.0)\n                $fatal(0, \"not positive %g\", x);\n            fpos = x;\n        end\n    endfunction\n"
    )
}

/// The modules of [`const_function_fatal_local`]: the name, the declarations behind `q` of
/// the model and `qi` of the instance (1 by default), the output `o_p`, and the name of
/// the local parameter if the twin has a range for it, which `q > 5` breaks. In the
/// declarations `@` stands where that range is written.
///
/// A local parameter that reads the model only, with what reads it: `rd` a default value,
/// `rb` a bound, `rf` a function that ends with `$fatal` for zero, `r2` a second local
/// parameter that reads the first, `ra` an array, `rx` an excluded value, `rn` an integer,
/// `rs` a string, `ri` a parameter of the instance, `rl` a local parameter that follows
/// the instance, `ro` no parameter; `ob` the `$fatal` in a bound of the local parameter.
/// `km`: a local parameter that follows the instance, through `$mfactor`.
const FATAL_LOCAL: [(&str, &str, &str, Option<&str>); 13] = [
    ("rd", "localparam real lm = fchk(q)@;\n    parameter real p = lm + 1.0;", "p", Some("lm")),
    (
        "rb",
        "localparam real lm = fchk(q)@;\n    parameter real p = 1.0 from (-inf:lm);",
        "p",
        Some("lm"),
    ),
    ("rf", "localparam real lm = fchk(q)@;\n    parameter real p = fpos(lm);", "p", Some("lm")),
    (
        "r2",
        "localparam real lm = fchk(q)@;\n    localparam real l2 = lm + 1.0;\n    parameter real p = l2 + 1.0;",
        "p",
        Some("lm"),
    ),
    (
        "ra",
        "localparam real la[0:1] = '{fchk(q), 1.0}@;\n    parameter real p = la[0] + la[1];",
        "p",
        Some("la"),
    ),
    ("rx", "localparam real lm = fchk(q)@;\n    parameter real p = 0.0 exclude lm;", "p", Some("lm")),
    ("rn", "localparam integer li = fint(q)@;\n    parameter real p = li + 1.0;", "p", Some("li")),
    (
        "rs",
        "localparam string ls = fstr(q);\n    parameter real p = (ls == \"seven\") ? 1.0 : 2.0;",
        "p",
        None,
    ),
    (
        "ri",
        "localparam real lm = fchk(q)@;\n    (* type = \"instance\" *) parameter real pi = lm + 1.0;\n    parameter real p = pi;",
        "p",
        Some("lm"),
    ),
    (
        "rl",
        "localparam real lm = fchk(q)@;\n    localparam real lf = lm + qi;\n    parameter real p = lf;",
        "p",
        Some("lm"),
    ),
    ("ro", "localparam real lm = fchk(q)@;\n    parameter real p = 1.0;", "lm + p", Some("lm")),
    (
        "ob",
        "localparam real lm = 1.0 from (-inf:fchk(q)];\n    parameter real p = lm + 1.0;",
        "p",
        None,
    ),
    (
        "km",
        "localparam real lf = fchk(q) * $mfactor@;\n    parameter real p = 1.0;",
        "lf + p",
        Some("lf"),
    ),
];

/// The modules `<name>_m`, with `$fatal` in the functions, and `<name>_t`, the twins
/// without it and with the range `from (-inf:10]` where `@` stands, of [`FATAL_LOCAL`]
fn fatal_local_source() -> String {
    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (name, decls, output, _) in FATAL_LOCAL {
        for (form, fatal, range) in [("m", true, ""), ("t", false, " from (-inf:10]")] {
            let functions = fatal_local_functions(fatal);
            let decls = decls.replace('@', range);
            src += &format!(
                "module {name}_{form}(a, b);\n    inout a, b;\n    electrical a, b;\n{functions}    parameter real q = 1.0;\n    (* type = \"instance\" *) parameter real qi = 1.0;\n    {decls}\n    (* desc = \"p\" *) real o_p;\n    analog begin\n        o_p = {output};\n        I(a, b) <+ 1m * V(a, b);\n    end\nendmodule\n\n"
            );
        }
    }
    src
}

/// What the module `name` of [`FATAL_LOCAL`] has for `q` of the model and `qi`: `p` as the
/// model keeps it (with `qi` of the model), and the output of an instance. The local
/// parameter is `2 q`.
fn fatal_local_values(name: &str, q: f64, qi: f64) -> (f64, f64) {
    let output = match name {
        "rb" | "rs" => 1.0,
        "rf" => 2.0 * q,
        "r2" => 2.0 * q + 2.0,
        "rx" => 0.0,
        "rl" => 2.0 * q + qi,
        "ob" => 2.0,
        _ => 2.0 * q + 1.0,
    };
    let kept = match name {
        "ro" | "km" => 1.0,
        "rl" => 2.0 * q + 1.0,
        _ => output,
    };
    (kept, output)
}

/// A local parameter that reads parameters of the model only (`localparam real lm =
/// fchk(q);`) has one value for the model and all its instances, and a parameter of the
/// model that reads it does not follow the instance: the set-up of the model works it out
/// from that value. So the `$fatal` of such a local parameter ends the set-up of the model,
/// as that of a parameter of the model does, before anything reads the value: with `q = 9`
/// the set-up of the model ends with the one message "fchk 9" and reports no parameter out
/// of its range, whatever reads the local parameter ([`FATAL_LOCAL`]: a default value, a
/// bound, an excluded value, a function with a `$fatal` of its own, a second local
/// parameter, an array, an integer, a string, a parameter of the instance, a local
/// parameter that follows, nothing), also where a bound of the local parameter makes the
/// call, and where the model has no instance; `p` is not worked out from a zero. The set-up
/// of an instance of such a model ends with the same message. This is not what the range
/// twin does, whose set-up of the model returns: only its instances are refused.
///
/// With a `q` that reaches no `$fatal` (1, 2 and 5) the model and its instances have the
/// values of the twin. A local parameter that follows the instance (`km`, through
/// `$mfactor`) stays as it was: the set-up of the model returns and that of the instance
/// ends. With `-s` and without. (Before, the set-up of the model went on with zero for the
/// local parameter: `p` was 1 for 19, was reported out of its range, or ended the set-up
/// with "not positive 0".)
pub fn const_function_fatal_local() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let well = SetUp { flags: 0, out_of_range: 0, log: Vec::new() };
    let fatal = |text: String| SetUp {
        flags: EVAL_RET_FLAG_FATAL,
        out_of_range: 0,
        log: vec![(LOG_LVL_FATAL, text)],
    };
    let mut wrong = Vec::new();
    let mut count = 0;
    for compact in [true, false] {
        let root_file = dir.join(format!("openvaf_param_const_function_fatal_local_{compact}.va"));
        std::fs::write(&root_file, fatal_local_source())?;
        let libs = compile_and_load_modules(&root_file, compact);
        for (name, _, _, local) in FATAL_LOCAL {
            for twin in [false, true] {
                let module_name = format!("{name}_{}", if twin { "t" } else { "m" });
                let desc = module(libs, &module_name);
                let lines: [&[(&str, f64)]; 6] = [
                    &[],
                    &[("q", 2.0)],
                    &[("q", 5.0)],
                    &[("q", 5.5)],
                    &[("q", 9.0)],
                    &[("q", 9.0), ("p", 0.5)],
                ];
                for on_model in lines {
                    let what = format!("compact={compact} {module_name} model {on_model:?}");
                    let q = on_model.first().map_or(1.0, |it| it.1);
                    let given = on_model.get(1).map(|it| it.1);
                    let reaches = q > 5.0;
                    let message = format!("fchk {q}\n");
                    let (model, set_up) = model_set_up(desc, on_model);
                    // the set-up of the model ends with the `$fatal` of a local parameter
                    // that reads the model only
                    let ends = reaches && !twin && name != "km";
                    let expected = if ends { fatal(message.clone()) } else { well.clone() };
                    count += 1;
                    if set_up != expected {
                        wrong.push(format!("{what}: the set-up of the model: {set_up:?}"));
                    }
                    // what the model keeps for p: nothing where its set-up ended before
                    let (kept, _) = fatal_local_values(name, q, 1.0);
                    let kept = if ends { given.unwrap_or(0.0) } else { given.unwrap_or(kept) };
                    let read = model.real_param(desc.param_id("p"));
                    count += 1;
                    if read != kept {
                        wrong
                            .push(format!("{what}: the model keeps {read} for p, expected {kept}"));
                    }
                    let instances: [&[(&str, f64)]; 2] = [&[], &[("qi", 2.0)]];
                    for on_instance in instances {
                        let what = format!("{what} instance {on_instance:?}");
                        let qi = on_instance.first().map_or(1.0, |it| it.1);
                        let set_up = instance_set_up(&model, on_instance);
                        let expected = match (reaches, twin, local) {
                            (false, _, _) | (true, true, None) => well.clone(),
                            (true, false, _) => fatal(message.clone()),
                            (true, true, Some(local)) => {
                                fatal(format!("local parameter {local} is out of bounds\n"))
                            }
                        };
                        count += 1;
                        if set_up != expected {
                            wrong.push(format!("{what}: the set-up of the instance: {set_up:?}"));
                            continue;
                        }
                        if expected != well || ends || given.is_some() {
                            continue;
                        }
                        let (instance, _sim) = instance_with(&model, &reals(on_instance))?;
                        let read = instance.real_opvar(&model, desc.opvar_id("o_p"));
                        let (_, value) = fatal_local_values(name, q, qi);
                        count += 1;
                        if read != value {
                            wrong.push(format!("{what}: o_p is {read}, expected {value}"));
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n")
    );
    Ok(())
}

/// The message of an initial value that reads the argument `arg` of its function `fun`
fn init_reads_arg(var: &str, arg: &str, fun: &str) -> String {
    format!("the initial value of variable '{var}' reads the argument '{arg}' of the analog function '{fun}'")
}

/// The functions of [`const_function_init`], each with a variable whose initial value is
/// no constant expression: a name; the functions, of which `f` is the last; the call of
/// `f`; whether a parameter can make that call (an output argument needs a variable); and
/// the errors: the message, a text of the source, and where in that text the error is
/// reported
#[allow(clippy::type_complexity)]
fn init_reads(
) -> Vec<(&'static str, &'static str, &'static str, bool, Vec<(String, &'static str, usize)>)> {
    let ring = |fun: &str| format!("the analog function '{fun}' calls itself");
    let variable = || "constant expressions must not contain variable references".to_owned();
    vec![
        (
            "arg",
            "    analog function real f;\n        input x;\n        real x;\n        real t = x;\n        f = t * 2.0;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(init_reads_arg("t", "x", "f"), "real t = x;", 9)],
        ),
        (
            "expression",
            "    analog function real f;\n        input x;\n        real x;\n        real t = 2.0 * x + 1.0;\n        f = t;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(init_reads_arg("t", "x", "f"), "2.0 * x + 1.0", 6)],
        ),
        (
            "integer",
            "    analog function real f;\n        input x, k;\n        real x;\n        integer k;\n        integer t = k;\n        f = t * x;\n    endfunction\n",
            "f(3.0, 2)",
            true,
            vec![(init_reads_arg("t", "k", "f"), "integer t = k;", 12)],
        ),
        (
            "output",
            "    analog function real f;\n        input x;\n        output y;\n        real x, y;\n        real t = y;\n        begin\n            y = x;\n            f = t;\n        end\n    endfunction\n",
            "f(3.0, o2)",
            false,
            vec![(init_reads_arg("t", "y", "f"), "real t = y;", 9)],
        ),
        (
            "inout",
            "    analog function real f;\n        input x;\n        inout y;\n        real x, y;\n        real t = y;\n        begin\n            y = x;\n            f = t;\n        end\n    endfunction\n",
            "f(3.0, o2)",
            false,
            vec![(init_reads_arg("t", "y", "f"), "real t = y;", 9)],
        ),
        (
            "element",
            "    analog function real f;\n        input x, y;\n        real x;\n        real y[0:1];\n        real t = y[1];\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0, '{1.0, 2.0})",
            true,
            vec![(init_reads_arg("t", "y", "f"), "real t = y[1];", 9)],
        ),
        (
            "index",
            "    analog function real f;\n        input x, y;\n        real x;\n        real y[0:1];\n        real t = y[k0];\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0, '{1.0, 2.0})",
            true,
            vec![(init_reads_arg("t", "y", "f"), "real t = y[k0];", 9)],
        ),
        (
            "array",
            "    analog function real f;\n        input x;\n        real x;\n        real v[0:1] = '{x, 1.0};\n        f = v[0] * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(init_reads_arg("v", "x", "f"), "'{x, 1.0}", 2)],
        ),
        (
            "block",
            "    analog function real f;\n        input x;\n        real x;\n        begin : blk\n            real t = x;\n            f = t * 2.0 + x;\n        end\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(init_reads_arg("t", "x", "f"), "real t = x;", 9)],
        ),
        (
            "two",
            "    analog function real f;\n        input x, y;\n        real x, y;\n        real t = x\n               + y;\n        f = t * 2.0;\n    endfunction\n",
            "f(3.0, 4.0)",
            true,
            vec![
                (init_reads_arg("t", "x", "f"), "real t = x\n", 9),
                (init_reads_arg("t", "y", "f"), "+ y;", 2),
            ],
        ),
        (
            "unused",
            "    analog function real f;\n        input x;\n        real x;\n        real u = x;\n        real t;\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(init_reads_arg("u", "x", "f"), "real u = x;", 9)],
        ),
        (
            "name",
            "    analog function real f;\n        input x;\n        real x;\n        real t = f;\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(
                "the initial value of variable 't' reads the value of the analog function 'f'"
                    .to_owned(),
                "real t = f;",
                9,
            )],
        ),
        (
            "back",
            "    analog function real g;\n        input x;\n        real x;\n        g = f(x) + 1.0;\n    endfunction\n    analog function real f;\n        input x;\n        real x;\n        real t = g(1.0);\n        f = x * t;\n    endfunction\n",
            "f(2.0)",
            true,
            vec![(ring("g"), "g = f(x) + 1.0;", 4), (ring("f"), "real t = g(1.0);", 9)],
        ),
        (
            "back_through_two",
            "    analog function real h;\n        input x;\n        real x;\n        h = f(x) + 1.0;\n    endfunction\n    analog function real g;\n        input x;\n        real x;\n        real u = h(1.0);\n        g = u + x;\n    endfunction\n    analog function real f;\n        input x;\n        real x;\n        real t = g(1.0);\n        f = x * t;\n    endfunction\n",
            "f(2.0)",
            true,
            vec![
                (ring("h"), "h = f(x) + 1.0;", 4),
                (ring("g"), "real u = h(1.0);", 9),
                (ring("f"), "real t = g(1.0);", 9),
            ],
        ),
        // an element of an array of variables of the function is a variable
        (
            "local_element",
            "    analog function real f;\n        input x;\n        real x;\n        real w[0:1];\n        real t = w[0];\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(variable(), "real t = w[0];", 9)],
        ),
        (
            "local_index",
            "    analog function real f;\n        input x;\n        real x;\n        real w[0:1];\n        real t = w[k0];\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(variable(), "real t = w[k0];", 9)],
        ),
        (
            "local_two",
            "    analog function real f;\n        input x;\n        real x;\n        real w[0:1];\n        real t = w[0]\n               + w[1];\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(variable(), "real t = w[0]\n", 9), (variable(), "+ w[1];", 2)],
        ),
        (
            "local_in_array",
            "    analog function real f;\n        input x;\n        real x;\n        real w[0:1];\n        real v[0:1] = '{w[1], 1.0};\n        f = v[0] * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(variable(), "'{w[1], 1.0}", 2)],
        ),
        (
            "local_block",
            "    analog function real f;\n        input x;\n        real x;\n        begin : blk\n            real w[0:1];\n            real t = w[1];\n            f = t * 2.0 + x;\n        end\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(variable(), "real t = w[1];", 9)],
        ),
        (
            "local_integer",
            "    analog function real f;\n        input x;\n        real x;\n        integer w[0:1];\n        integer t = w[1];\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(variable(), "integer t = w[1];", 12)],
        ),
        (
            "local_initialized",
            "    analog function real f;\n        input x;\n        real x;\n        real w[0:1] = '{3.0, 4.0};\n        real t = w[1];\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(variable(), "real t = w[1];", 9)],
        ),
        // so is such an array that is passed to a function as a whole
        (
            "local_whole",
            "    analog function real fs2;\n        input ar;\n        real ar[0:1];\n        fs2 = ar[0] + ar[1];\n    endfunction\n    analog function real f;\n        input x;\n        real x;\n        real w[0:1];\n        real t = fs2(w);\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(variable(), "real t = fs2(w);", 13)],
        ),
        (
            "local_whole_sum",
            "    analog function real fs2;\n        input ar;\n        real ar[0:1];\n        fs2 = ar[0] + ar[1];\n    endfunction\n    analog function real f;\n        input x;\n        real x;\n        real w[0:1];\n        real v[0:1];\n        real t = fs2(w)\n               + fs2(v);\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0)",
            true,
            vec![(variable(), "real t = fs2(w)\n", 13), (variable(), "+ fs2(v);", 6)],
        ),
        // an argument that is an array, passed as a whole, is an argument that is read
        (
            "arg_whole",
            "    analog function real fs2;\n        input ar;\n        real ar[0:1];\n        fs2 = ar[0] + ar[1];\n    endfunction\n    analog function real f;\n        input x, y;\n        real x;\n        real y[0:1];\n        real t = fs2(y);\n        f = t * 2.0 + x;\n    endfunction\n",
            "f(3.0, '{1.0, 2.0})",
            true,
            vec![(init_reads_arg("t", "y", "f"), "real t = fs2(y);", 13)],
        ),
    ]
}

/// The initial value of a variable of an analog function is a constant expression
/// ("real_identifier = constant_expression", Verilog-AMS 2023, Syntax 3-1): one that reads
/// an argument of the function (an input, an output or an inout one, an element of one
/// that is an array) or the value of the function is an error at the read, and one that
/// calls a function which leads back to its own is the error of a function that calls
/// itself. An element of an array of variables of the function is a variable, as the
/// name of one is ("constant expressions must not contain variable references"): by a
/// number and by an index, in the initial value of an array, in a named block, for an
/// integer, and where the array has initial values itself; two elements are two errors.
/// Such an array that is passed to a function as a whole (`real t = fs2(w);`) is the same
/// error, one at each array; an argument that is an array is an argument that is read.
/// So it is where a parameter calls the function, where only the analog block
/// does and where nothing does, with `-s` and without: each source of [`init_reads`] is
/// refused with its errors and nothing else, without a panic and without a file beside
/// the source. (The compiler of record, commit c024c366, ended with a panic in the first
/// two places and compiled the third. The messages in one module are in the UI test
/// `param_const_function_init`.)
///
/// An array parameter that is passed as a whole is a constant: `real t = fs2(arr);`
/// compiles in the three places and has the sum of the elements.
pub fn const_function_init() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong: Vec<String> = Vec::new();
    let mut count = 0;
    for compact in [true, false] {
        for (name, functions, call, by_param, errors) in init_reads() {
            // what calls the function: a parameter, the analog block only, nothing
            for caller in ["parameter", "analog", "nothing"] {
                if caller == "parameter" && !by_param {
                    continue;
                }
                let value = if caller == "parameter" { call } else { "1.0" };
                let read = if caller == "analog" { call } else { "p" };
                let src = format!(
                    "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n    parameter integer k0 = 1;\n{functions}    parameter real p = {value};\n    real o, o2;\n    analog begin\n        o2 = 1.0;\n        o = {read};\n        I(a, b) <+ o * V(a, b);\n    end\nendmodule\n"
                );
                let stem = format!("openvaf_param_const_function_init_{name}_{caller}_{compact}");
                let (mut outcome, diagnostics, left) = outcome_of(&dir, &stem, &src, compact)?;
                if outcome.is_none() {
                    let mut expected: Vec<(String, String)> = errors
                        .iter()
                        .map(|(message, text, offset)| {
                            let at = src.find(text).expect("the text is in the source") + offset;
                            let (line, column) = place_at(&src, at);
                            (message.clone(), format!("/{stem}.va:{line}:{column}"))
                        })
                        .collect();
                    let mut found: Vec<(String, String)> = errors_of(&diagnostics)
                        .into_iter()
                        .map(|(message, at, _)| (message, at))
                        .collect();
                    expected.sort();
                    found.sort();
                    if found != expected {
                        outcome = Some(format!("reported {found:?}, expected {expected:?}"));
                    }
                }
                if !left.is_empty() {
                    let outcome = outcome.get_or_insert_with(|| "refused".to_owned());
                    outcome.push_str(&format!(", left {}", left.join(" ")));
                }
                count += 1;
                if let Some(outcome) = outcome {
                    let mode = if compact { "" } else { " (-s)" };
                    wrong.push(format!("{name}, called by {caller}{mode}: {outcome}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} sources are not refused with their errors:\n{}",
        wrong.len(),
        wrong.join("\n")
    );

    // an array parameter as a whole: 2 * (1 + 2) where a parameter or the analog block
    // calls the function
    for compact in [true, false] {
        for (caller, kept, output) in
            [("parameter", 6.0, 6.0), ("analog", 1.0, 6.0), ("nothing", 1.0, 1.0)]
        {
            let value = if caller == "parameter" { "f(2.0)" } else { "1.0" };
            let read = if caller == "analog" { "f(2.0)" } else { "p" };
            let src = format!(
                "`include \"disciplines.vams\"\nmodule m(a, b);\n    inout a, b;\n    electrical a, b;\n    parameter real arr[0:1] = '{{1.0, 2.0}};\n    analog function real fs2;\n        input ar;\n        real ar[0:1];\n        fs2 = ar[0] + ar[1];\n    endfunction\n    analog function real f;\n        input x;\n        real x;\n        real t = fs2(arr);\n        f = x * t;\n    endfunction\n    parameter real p = {value};\n    (* desc = \"o\" *) real o;\n    analog begin\n        o = {read};\n        I(a, b) <+ 1m * V(a, b);\n    end\nendmodule\n"
            );
            let root_file = dir.join(format!(
                "openvaf_param_const_function_init_param_array_{caller}_{compact}.va"
            ));
            std::fs::write(&root_file, src)?;
            let what =
                format!("compact={compact}: an array parameter as a whole, called by {caller}");
            let (outcome, lib_file) = not_refused_with_library(&root_file, compact);
            assert_eq!(outcome.as_deref(), Some("compiled"), "{what}");
            let desc = module(modules_of(&lib_file.expect("compiled")), "m");
            let (model, set_up) = model_set_up(desc, &[]);
            assert_eq!((set_up.flags, set_up.out_of_range), (0, 0), "{what}");
            assert_eq!(model.real_param(desc.param_id("p")), kept, "{what}: p");
            let (instance, _sim) = instance_with(&model, &[])?;
            assert_eq!(instance.real_opvar(&model, desc.opvar_id("o")), output, "{what}: o");
        }
    }
    Ok(())
}

/// How long the set-ups of one netlist may take ([`within`])
const SET_UP_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// What `run` returns, if it returns within `limit`. It runs on a thread of its own, which
/// is left to itself where it does not return: it ends with the tests. So a set-up that
/// does not return fails its test and does not hold up the others.
fn within<T: 'static>(limit: std::time::Duration, run: impl FnOnce() -> T + 'static) -> Option<T> {
    /// What goes to the thread and back: the data of a model stands behind a pointer
    struct Handed<T>(T);
    unsafe impl<T> Send for Handed<T> {}
    impl<T> Handed<T> {
        fn take(self) -> T {
            self.0
        }
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let run = Handed(run);
    std::thread::spawn(move || {
        let run = run.take();
        let _ = sender.send(Handed(run()));
    });
    receiver.recv_timeout(limit).ok().map(Handed::take)
}

/// A line of a netlist: the parameters that it gives
type Line = &'static [(&'static str, f64)];

/// How the set-up of a model ends
#[derive(Clone, Copy, PartialEq)]
enum ModelEnds {
    /// It returns without a flag, an error or a message
    Well,
    /// With a `$fatal`: the flag and the one message
    Fatal(&'static str),
    /// It reports so many parameters out of their ranges, and nothing else
    OutOfRange(u32),
}

/// What an instance does
#[derive(Clone, Copy)]
enum InstanceEnds {
    /// Its set-up returns without a flag, an error or a message, and its evaluation gives
    /// these outputs `o1`, `o2`, ...
    Runs(&'static [f64]),
    /// Its set-up ends with a `$fatal`: the flag and the one message
    Fatal(&'static str),
}

/// A model and its instances, with what is expected of them ([`netlist_wrong`])
struct Netlist {
    /// The line of the model
    model: Line,
    /// How the set-up of the model ends
    ends: ModelEnds,
    /// What the model keeps for some of its parameters after its set-up (`pa[0]`: an
    /// element of an array)
    kept: Line,
    /// The line of each instance and what it does
    instances: &'static [(Line, InstanceEnds)],
}

/// The parameters of the netlists that are integers
const NETLIST_INTEGERS: [&str; 2] = ["k0", "ki"];

/// A module for [`netlist_wrong`]: the functions, the declarations and the statements of
/// its analog block, which assign the outputs `o1`, `o2`, ... (`outputs` of them)
fn netlist_module(name: &str, functions: &str, decls: &str, stmts: &str, outputs: usize) -> String {
    let outputs: String =
        (1..=outputs).map(|n| format!("    (* desc = \"o{n}\" *) real o{n};\n")).collect();
    format!(
        "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n{outputs}{functions}    {decls}\n    analog begin\n        {stmts}\n        I(a, b) <+ 1m * V(a, b);\n    end\nendmodule\n\n"
    )
}

/// The number of checks of the netlist `net` with a model of `desc`, and those that are
/// not as expected. The set-up of the model ends as `net` says and the model keeps what
/// it says; a second set-up does the same and leaves every byte of the model. Where the
/// set-up of the model returns well, each instance ends its set-up with its `$fatal`, or
/// is set up well and evaluated with its outputs, and a second set-up of it leaves every
/// byte of the instance.
fn netlist_wrong(desc: &'static OsdiDescriptor, net: &Netlist) -> (usize, Vec<String>) {
    let well = SetUp { flags: 0, out_of_range: 0, log: Vec::new() };
    let fatal = |text: &str| SetUp {
        flags: EVAL_RET_FLAG_FATAL,
        out_of_range: 0,
        log: vec![(LOG_LVL_FATAL, text.to_owned())],
    };
    let mut wrong = Vec::new();
    let mut count = 0;
    let mut check = |ok: bool, what: String| {
        count += 1;
        if !ok {
            wrong.push(what)
        }
    };
    let model = desc.new_model();
    for &(name, val) in net.model {
        let id = desc.param_id(name);
        if NETLIST_INTEGERS.contains(&name) {
            model.set_int_param(id, val as i32)
        } else {
            model.set_real_param(id, val)
        }
    }
    let data = || {
        let size = desc.model_size as usize;
        unsafe { std::slice::from_raw_parts(model.data as *const u8, size) }.to_vec()
    };
    let set_up = set_up_model(&model);
    let expected = match net.ends {
        ModelEnds::Well => well.clone(),
        ModelEnds::Fatal(text) => fatal(text),
        ModelEnds::OutOfRange(out_of_range) => SetUp { flags: 0, out_of_range, log: Vec::new() },
    };
    check(set_up == expected, format!("the set-up of the model: {set_up:?}"));
    for &(name, val) in net.kept {
        let read = match name.split_once('[') {
            Some((array, index)) => {
                let index: usize = index.trim_end_matches(']').parse().unwrap();
                model.real_array_param(desc.param_id(array))[index]
            }
            None if NETLIST_INTEGERS.contains(&name) => {
                f64::from(model.int_param(desc.param_id(name)))
            }
            None => model.real_param(desc.param_id(name)),
        };
        check(read == val, format!("the model keeps {read} for {name}, expected {val}"));
    }
    let before = data();
    let again = set_up_model(&model);
    let same = before == data();
    check(
        again == expected && same,
        format!("a second set-up of the model: {again:?}, the same bytes: {same}"),
    );
    if net.ends != ModelEnds::Well {
        return (count, wrong);
    }
    for &(line, ends) in net.instances {
        let what = format!("an instance {line:?}");
        let set_up = instance_set_up(&model, line);
        let outputs = match ends {
            InstanceEnds::Fatal(text) => {
                check(set_up == fatal(text), format!("{what}: its set-up: {set_up:?}"));
                continue;
            }
            InstanceEnds::Runs(outputs) => outputs,
        };
        check(set_up == well, format!("{what}: its set-up: {set_up:?}"));
        if set_up != well {
            continue;
        }
        let instance = match instance_with(&model, &reals(line)) {
            Ok((instance, _sim)) => instance,
            Err(err) => {
                check(false, format!("{what}: {err:?}"));
                continue;
            }
        };
        for (n, &val) in outputs.iter().enumerate() {
            let read = instance.real_opvar(&model, desc.opvar_id(&format!("o{}", n + 1)));
            check(read == val, format!("{what}: o{} is {read}, expected {val}", n + 1));
        }
        let data = || {
            let size = desc.instance_size as usize;
            unsafe { std::slice::from_raw_parts(instance.data as *const u8, size) }.to_vec()
        };
        let before = data();
        let again = instance.setup_again(&model, desc.num_terminals, 300.0, false);
        let same = before == data();
        check(
            again.is_ok() && same,
            format!("{what}: a second set-up: {again:?}, the same bytes: {same}"),
        );
    }
    (count, wrong)
}

/// The functions of [`GIVEN`]: `need` always runs `$fatal`; `fg` and `fi` ask whether `p2`
/// is given, in `?:` and in `if`
const GIVEN_FUNCTIONS: &str = r#"    analog function real need;
        input x;
        real x;
        begin
            $fatal(0, "p must be given");
            need = x;
        end
    endfunction
    analog function real fg;
        input x;
        real x;
        fg = $param_given(p2) ? x : 2.0 * x;
    endfunction
    analog function real fi;
        input x;
        real x;
        begin
            if ($param_given(p2))
                fi = x;
            else
                fi = 2.0 * x;
        end
    endfunction
"#;

/// `p2` is not given: the set-up ends with the `$fatal` of its default value
const NOT_GIVEN: &str = "p must be given\n";

/// The modules of [`const_function_given`]: the name, the declarations, the statements
/// that assign the outputs, and the netlists. `p2` has a default value that always runs
/// `$fatal`, and another value asks whether `p2` is given: `gq` a function of an earlier
/// parameter in `?:`, `gf` in `if`, `gb` in a bound of an earlier parameter, `g2` two
/// functions of two earlier parameters, `gh` a later parameter, `gx` an earlier and a
/// later one, `gn` an earlier one where `p2` is a parameter of the instance, `gk` a
/// parameter of a named block that stands in front of `p2`.
const GIVEN: [(&str, &str, &str, &[Netlist]); 8] = [
    (
        "gq",
        "parameter real p1 = fg(3.0);\n    parameter real p2 = need(1.0);",
        "o1 = p1;\n        o2 = p2;",
        &GIVEN_BEFORE,
    ),
    (
        "gf",
        "parameter real p1 = fi(3.0);\n    parameter real p2 = need(1.0);",
        "o1 = p1;\n        o2 = p2;",
        &GIVEN_BEFORE,
    ),
    (
        "gb",
        "parameter real p1 = 3.0 from [fg(0.25):inf);\n    parameter real p2 = need(1.0);",
        "o1 = p1;\n        o2 = p2;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Fatal(NOT_GIVEN),
                kept: &[("p1", 3.0), ("p2", 0.0)],
                instances: &[],
            },
            Netlist {
                model: &[("p2", 4.0)],
                ends: ModelEnds::Well,
                kept: &[("p1", 3.0), ("p2", 4.0)],
                instances: &[(&[], InstanceEnds::Runs(&[3.0, 4.0]))],
            },
            // the bound is 0.25 where p2 is given
            Netlist {
                model: &[("p2", 4.0), ("p1", 0.2)],
                ends: ModelEnds::OutOfRange(1),
                kept: &[],
                instances: &[],
            },
            Netlist {
                model: &[("p2", 4.0), ("p1", 0.3)],
                ends: ModelEnds::Well,
                kept: &[("p1", 0.3)],
                instances: &[(&[], InstanceEnds::Runs(&[0.3, 4.0]))],
            },
        ],
    ),
    (
        "g2",
        "parameter real p0 = fg(1.0);\n    parameter real p1 = fi(3.0) + fg(2.0);\n    parameter real p2 = need(1.0);",
        "o1 = p1;\n        o2 = p2;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Fatal(NOT_GIVEN),
                kept: &[("p0", 2.0), ("p1", 10.0), ("p2", 0.0)],
                instances: &[],
            },
            Netlist {
                model: &[("p2", 4.0)],
                ends: ModelEnds::Well,
                kept: &[("p0", 1.0), ("p1", 5.0)],
                instances: &[(&[], InstanceEnds::Runs(&[5.0, 4.0]))],
            },
        ],
    ),
    (
        "gh",
        "parameter real p2 = need(1.0);\n    parameter real p1 = $param_given(p2) ? 1.0 : 2.0;",
        "o1 = p1;\n        o2 = p2;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Fatal(NOT_GIVEN),
                kept: &[("p2", 0.0), ("p1", 0.0)],
                instances: &[],
            },
            Netlist {
                model: &[("p2", 4.0)],
                ends: ModelEnds::Well,
                kept: &[("p1", 1.0)],
                instances: &[(&[], InstanceEnds::Runs(&[1.0, 4.0]))],
            },
        ],
    ),
    (
        "gx",
        "parameter real p0 = fg(3.0);\n    parameter real p2 = need(1.0);\n    parameter real p1 = $param_given(p2) ? fi(1.0) : 2.0;",
        "o1 = p1;\n        o2 = p2;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Fatal(NOT_GIVEN),
                kept: &[("p0", 6.0), ("p2", 0.0), ("p1", 0.0)],
                instances: &[],
            },
            Netlist {
                model: &[("p2", 4.0)],
                ends: ModelEnds::Well,
                kept: &[("p0", 3.0), ("p1", 1.0)],
                instances: &[(&[], InstanceEnds::Runs(&[1.0, 4.0]))],
            },
        ],
    ),
    // p1 follows the instance
    (
        "gn",
        "parameter real p1 = fg(3.0);\n    (* type = \"instance\" *) parameter real p2 = need(1.0);",
        "o1 = p1;\n        o2 = p2;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("p1", 6.0)],
                instances: &[
                    (&[], InstanceEnds::Fatal(NOT_GIVEN)),
                    (&[("p2", 4.0)], InstanceEnds::Runs(&[3.0, 4.0])),
                ],
            },
            Netlist {
                model: &[("p2", 4.0)],
                ends: ModelEnds::Well,
                kept: &[("p1", 3.0), ("p2", 4.0)],
                instances: &[
                    (&[], InstanceEnds::Runs(&[3.0, 4.0])),
                    (&[("p2", 5.0)], InstanceEnds::Runs(&[3.0, 5.0])),
                ],
            },
        ],
    ),
    (
        "gk",
        "analog begin : blk\n        parameter real b1 = fg(3.0);\n        o1 = b1;\n    end\n    parameter real p2 = need(1.0);",
        "o2 = p2;",
        &[
            Netlist { model: &[], ends: ModelEnds::Fatal(NOT_GIVEN), kept: &[], instances: &[] },
            Netlist {
                model: &[("p2", 4.0)],
                ends: ModelEnds::Well,
                kept: &[],
                instances: &[(&[], InstanceEnds::Runs(&[3.0, 4.0]))],
            },
        ],
    ),
];

/// The netlists of `gq` and `gf`
const GIVEN_BEFORE: [Netlist; 3] = [
    // what stands in front of p2 has its value, p2 none
    Netlist {
        model: &[],
        ends: ModelEnds::Fatal(NOT_GIVEN),
        kept: &[("p1", 6.0), ("p2", 0.0)],
        instances: &[],
    },
    Netlist {
        model: &[("p2", 4.0)],
        ends: ModelEnds::Well,
        kept: &[("p1", 3.0), ("p2", 4.0)],
        instances: &[(&[], InstanceEnds::Runs(&[3.0, 4.0]))],
    },
    Netlist {
        model: &[("p2", 4.0), ("p1", 7.0)],
        ends: ModelEnds::Well,
        kept: &[("p1", 7.0)],
        instances: &[(&[], InstanceEnds::Runs(&[7.0, 4.0]))],
    },
];

/// Where the value of a parameter begins is where its own set-up asks whether it is
/// given. `$param_given` of it that another value asks, in an analog function (in `?:`,
/// in `if`), in a bound, in front of the parameter, behind it or on both sides, is none of
/// that: a default value that always runs `$fatal` makes a parameter that has to be given
/// there too ([`const_function_fatal_default`]). Each module of [`GIVEN`] compiles; the
/// set-up that works the default value out ends with "p must be given" where `p2` is not
/// given (that of the model, or that of the instance for a parameter of the instance),
/// what stands in front of `p2` has the value of a `p2` that is not given, and with `p2`
/// given the set-ups return and the other parameters have the values of a `p2` that is
/// given. With `-s` and without; each module is a source of its own. (Before, each module
/// but `gh` was the error "the value or the range of parameter 'p2' ... never ends": the
/// compiler took the place where the earlier value asks for the start of the value of
/// `p2`. The compiler of record, commit c024c366, ended with a panic. The compile results
/// of more forms are in `cli::fatal_in_param`.)
pub fn const_function_given() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    let mut count = 0;
    'all: for compact in [true, false] {
        let mode = if compact { "" } else { " (-s)" };
        for (name, decls, stmts, nets) in GIVEN {
            let root_file =
                dir.join(format!("openvaf_param_const_function_given_{name}_{compact}.va"));
            let src = netlist_module(name, GIVEN_FUNCTIONS, decls, stmts, 2);
            std::fs::write(&root_file, format!("`include \"disciplines.vams\"\n{src}"))?;
            count += 1;
            let (outcome, lib_file) = not_refused_with_library(&root_file, compact);
            if outcome.as_deref() != Some("compiled") {
                let outcome = outcome.unwrap_or_else(|| "refused with diagnostics".to_owned());
                wrong.push(format!("{name}{mode}: not compiled: {outcome}"));
                continue;
            }
            let desc = module(modules_of(&lib_file.expect("compiled")), name);
            for net in nets {
                let what = format!("{name}{mode} model {:?}", net.model);
                let Some((checks, found)) = within(SET_UP_LIMIT, move || netlist_wrong(desc, net))
                else {
                    count += 1;
                    wrong.push(format!("{what}: the set-ups did not return within 20 s"));
                    break 'all;
                };
                count += checks;
                wrong.extend(found.into_iter().map(|it| format!("{what}: {it}")));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n")
    );
    Ok(())
}

/// The functions of [`STOPPED`]. `fchk` runs `$fatal` for an argument above 5. `fdbl`
/// doubles its argument until it is 100 or more, which it never is from zero; `fdbli` is
/// the same with an integer as its value.
const STOPPED_FUNCTIONS: &str = r#"    analog function real fchk;
        input x;
        real x;
        begin
            if (x > 5.0)
                $fatal(0, "fchk %g", x);
            fchk = 2.0 * x;
        end
    endfunction
    analog function real fdbl;
        input x;
        real x;
        real t;
        begin
            t = x;
            while (t < 100.0)
                t = t * 2.0;
            fdbl = t;
        end
    endfunction
    analog function integer fdbli;
        input x;
        real x;
        real t;
        begin
            t = x;
            while (t < 100.0)
                t = t * 2.0;
            fdbli = t;
        end
    endfunction
    (* type = "instance" *) parameter real qi = 1.0;
"#;

/// An instance whose `qi` is 9 ends its set-up with the `$fatal` of `fchk`
const FCHK_9: InstanceEnds = InstanceEnds::Fatal("fchk 9\n");

/// The netlists of a module of [`STOPPED`] with `pf = fchk(qi)` and a reader of `pf` that
/// is worked out with `fdbl`: what the model keeps for the reader, by its name, and the
/// outputs `pf` and the reader
macro_rules! stopped_reader {
    ($reader:literal) => {
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pf", 2.0), ($reader, 128.0)],
                instances: &[(&[], InstanceEnds::Runs(&[2.0, 128.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ($reader, 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 128.0])), (&[], FCHK_9)],
            },
        ]
    };
}

/// The modules of [`const_function_stopped`]: the name, the declarations behind `qi` of
/// the instance (1 by default), the statements that assign the outputs, and the netlists.
///
/// `pf = fchk(qi)` follows the instance: with `qi = 9` on the line of the model its
/// `$fatal` is taken out of the set-up of the model, which keeps zero for `pf`. What
/// reads `pf`: `sl` a default value (the review's C10), `sc` a chain of two, `ss` beside
/// a parameter that reads `qi` and not `pf`, `si` an integer, `sa` an element of an
/// array, `sk` a parameter of a named block, `sb` a bound, `sx` an excluded value, `sp` a
/// local parameter, `sn` a parameter of the instance, `sd` a function in its statements.
/// `sg`: the `$fatal` in a bound of `pf`. `se`: one element of an array is stopped, and
/// the readers read it, the other one, and one that an index selects. `sr`: a bound of a
/// parameter that the line of the model gives reads `pf` (the review's D09). `st`: the
/// read of `pf` stands in an arm of `?:` that the values of the model do not take (the
/// review's A45).
const STOPPED: [(&str, &str, &str, &[Netlist]); 15] = [
    (
        "sl",
        "parameter real pf = fchk(qi);\n    parameter real pl = fdbl(pf);",
        "o1 = pf;\n        o2 = pl;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pf", 2.0), ("pl", 128.0)],
                instances: &[
                    (&[], InstanceEnds::Runs(&[2.0, 128.0])),
                    (&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 128.0])),
                    (&[("qi", 3.0)], InstanceEnds::Runs(&[6.0, 192.0])),
                    (&[("qi", 9.0)], FCHK_9),
                ],
            },
            Netlist {
                model: &[("qi", 2.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 4.0), ("pl", 128.0)],
                instances: &[(&[], InstanceEnds::Runs(&[4.0, 128.0]))],
            },
            // the set-up of the model returns, and no instance that does not reach the
            // `$fatal` is refused
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pl", 0.0)],
                instances: &[
                    (&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 128.0])),
                    (&[], FCHK_9),
                    (&[("qi", 3.0)], InstanceEnds::Runs(&[6.0, 192.0])),
                ],
            },
            Netlist {
                model: &[("qi", 5.5)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pl", 0.0)],
                instances: &[(&[], InstanceEnds::Fatal("fchk 5.5\n"))],
            },
            // the reader is given on the line of the model
            Netlist {
                model: &[("qi", 9.0), ("pl", 5.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pl", 5.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 5.0])), (&[], FCHK_9)],
            },
            // pf is given: no `$fatal` is reached
            Netlist {
                model: &[("qi", 9.0), ("pf", 3.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 3.0), ("pl", 192.0)],
                instances: &[
                    (&[], InstanceEnds::Runs(&[3.0, 192.0])),
                    (&[("qi", 2.0)], InstanceEnds::Runs(&[3.0, 192.0])),
                ],
            },
        ],
    ),
    (
        "sc",
        "parameter real pf = fchk(qi);\n    parameter real pl = fdbl(pf);\n    parameter real p3 = fdbl(pl / 64.0);",
        "o1 = pl;\n        o2 = p3;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pl", 128.0), ("p3", 128.0)],
                instances: &[
                    (&[], InstanceEnds::Runs(&[128.0, 128.0])),
                    (&[("qi", 3.0)], InstanceEnds::Runs(&[192.0, 192.0])),
                ],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pl", 0.0), ("p3", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[128.0, 128.0])), (&[], FCHK_9)],
            },
            // pl is given: p3 reads a value of the line of the model
            Netlist {
                model: &[("qi", 9.0), ("pl", 5.0)],
                ends: ModelEnds::Well,
                kept: &[("pl", 5.0), ("p3", 160.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[5.0, 160.0]))],
            },
        ],
    ),
    // the sibling has the copy that it always had
    (
        "ss",
        "parameter real pf = fchk(qi);\n    parameter real ps = fdbl(qi);\n    parameter real pl = fdbl(pf);",
        "o1 = ps;\n        o2 = pl;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("ps", 128.0), ("pl", 128.0)],
                instances: &[(&[], InstanceEnds::Runs(&[128.0, 128.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("ps", 144.0), ("pf", 0.0), ("pl", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[128.0, 128.0])), (&[], FCHK_9)],
            },
        ],
    ),
    (
        "si",
        "parameter real pf = fchk(qi);\n    parameter integer ki = fdbli(pf);",
        "o1 = pf;\n        o2 = ki;",
        stopped_reader!("ki"),
    ),
    (
        "sa",
        "parameter real pf = fchk(qi);\n    parameter real pa[0:1] = '{fdbl(pf), 1.0};",
        "o1 = pa[0];\n        o2 = pa[1];",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pa[0]", 128.0), ("pa[1]", 1.0)],
                instances: &[(&[], InstanceEnds::Runs(&[128.0, 1.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pa[0]", 0.0), ("pa[1]", 1.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[128.0, 1.0])), (&[], FCHK_9)],
            },
        ],
    ),
    (
        "sk",
        "",
        "begin : blk\n            parameter real bl = fchk(qi);\n            parameter real bp = fdbl(bl);\n            o1 = bl;\n            o2 = bp;\n        end",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[],
                instances: &[(&[], InstanceEnds::Runs(&[2.0, 128.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 128.0])), (&[], FCHK_9)],
            },
        ],
    ),
    (
        "sb",
        "parameter real pf = fchk(qi);\n    parameter real pb = 1.0 from (-inf:fdbl(pf)];",
        "o1 = pf;\n        o2 = pb;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pb", 1.0)],
                instances: &[(&[], InstanceEnds::Runs(&[2.0, 1.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pb", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 1.0])), (&[], FCHK_9)],
            },
            Netlist {
                model: &[("qi", 9.0), ("pb", 7.0)],
                ends: ModelEnds::Well,
                kept: &[("pb", 7.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 7.0]))],
            },
        ],
    ),
    (
        "sx",
        "parameter real pf = fchk(qi);\n    parameter real px = 1.0 exclude fdbl(pf);",
        "o1 = pf;\n        o2 = px;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("px", 1.0)],
                instances: &[(&[], InstanceEnds::Runs(&[2.0, 1.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("px", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 1.0])), (&[], FCHK_9)],
            },
        ],
    ),
    (
        "sp",
        "parameter real pf = fchk(qi);\n    localparam real lp = fdbl(pf);",
        "o1 = pf;\n        o2 = lp;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[],
                instances: &[(&[], InstanceEnds::Runs(&[2.0, 128.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 128.0])), (&[], FCHK_9)],
            },
        ],
    ),
    (
        "sn",
        "parameter real pf = fchk(qi);\n    (* type = \"instance\" *) parameter real pi = fdbl(pf);",
        "o1 = pf;\n        o2 = pi;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pi", 128.0)],
                instances: &[(&[], InstanceEnds::Runs(&[2.0, 128.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pi", 0.0)],
                instances: &[
                    (&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 128.0])),
                    (&[("qi", 2.0), ("pi", 7.0)], InstanceEnds::Runs(&[4.0, 7.0])),
                    (&[], FCHK_9),
                ],
            },
        ],
    ),
    (
        "sd",
        "parameter real pf = fchk(qi);\n    analog function real fdir;\n        input x;\n        real x;\n        real t;\n        begin\n            t = pf * x;\n            while (t < 100.0)\n                t = t * 2.0;\n            fdir = t;\n        end\n    endfunction\n    parameter real pd = fdir(1.0);",
        "o1 = pf;\n        o2 = pd;",
        stopped_reader!("pd"),
    ),
    // the range counts as the value does: a pf that is given stays, and what reads it is
    // not worked out where the bound of pf comes to the `$fatal`
    (
        "sg",
        "parameter real pf = 1.0 from (-inf:fchk(qi) + 10.0];\n    parameter real pl = fdbl(pf);",
        "o1 = pf;\n        o2 = pl;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pf", 1.0), ("pl", 128.0)],
                instances: &[(&[], InstanceEnds::Runs(&[1.0, 128.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pl", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[1.0, 128.0])), (&[], FCHK_9)],
            },
            Netlist {
                model: &[("pf", 3.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 3.0), ("pl", 192.0)],
                instances: &[(&[], InstanceEnds::Runs(&[3.0, 192.0]))],
            },
            Netlist {
                model: &[("qi", 9.0), ("pf", 3.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 3.0), ("pl", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[3.0, 192.0])), (&[], FCHK_9)],
            },
        ],
    ),
    // the value that is stopped is the element
    (
        "se",
        "parameter integer k0 = 1;\n    parameter real pa[0:1] = '{fchk(qi), 3.0};\n    parameter real r0 = fdbl(pa[0]);\n    parameter real r1 = fdbl(pa[1]);\n    parameter real rk = fdbl(pa[k0]);",
        "o1 = r0;\n        o2 = r1;\n        o3 = rk;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pa[0]", 2.0), ("pa[1]", 3.0), ("r0", 128.0), ("r1", 192.0), ("rk", 192.0)],
                instances: &[(&[], InstanceEnds::Runs(&[128.0, 192.0, 192.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pa[0]", 0.0), ("pa[1]", 3.0), ("r0", 0.0), ("r1", 192.0), ("rk", 192.0)],
                instances: &[
                    (&[("qi", 2.0)], InstanceEnds::Runs(&[128.0, 192.0, 192.0])),
                    (&[], FCHK_9),
                ],
            },
            Netlist {
                model: &[("qi", 9.0), ("k0", 0.0)],
                ends: ModelEnds::Well,
                kept: &[("r0", 0.0), ("r1", 192.0), ("rk", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[128.0, 192.0, 128.0]))],
            },
            Netlist {
                model: &[("k0", 0.0)],
                ends: ModelEnds::Well,
                kept: &[("rk", 128.0)],
                instances: &[],
            },
        ],
    ),
    // a range that reads a stopped value is not worked out to its end: a pr that is given
    // stays, and pz, which reads it, is not worked out
    (
        "sr",
        "parameter real pf = fchk(qi);\n    parameter real pr = 170.0 from [fdbl(pf):inf);\n    parameter real pz = pr + 1.0;",
        "o1 = pr;\n        o2 = pz;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pf", 2.0), ("pr", 170.0), ("pz", 171.0)],
                instances: &[
                    (&[], InstanceEnds::Runs(&[170.0, 171.0])),
                    (&[("qi", 2.0)], InstanceEnds::Runs(&[170.0, 171.0])),
                    (&[("qi", 9.0)], FCHK_9),
                ],
            },
            Netlist {
                model: &[("qi", 9.0), ("pr", 170.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pr", 170.0), ("pz", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[170.0, 171.0])), (&[], FCHK_9)],
            },
            Netlist {
                model: &[("qi", 9.0), ("pr", 180.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pr", 180.0), ("pz", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[180.0, 181.0]))],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pr", 0.0), ("pz", 0.0)],
                instances: &[(&[("qi", 2.0)], InstanceEnds::Runs(&[170.0, 171.0])), (&[], FCHK_9)],
            },
            Netlist {
                model: &[("qi", 2.0), ("pr", 170.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 4.0), ("pr", 170.0), ("pz", 171.0)],
                instances: &[(&[], InstanceEnds::Runs(&[170.0, 171.0]))],
            },
        ],
    ),
    // what reads is by the way that the values of the model take: with qi = 9 the arm
    // that reads pf is not taken, and pl is worked out
    (
        "st",
        "parameter real pf = fchk(qi);\n    parameter real pl = (qi < 5.0) ? fdbl(pf) : 55.0;",
        "o1 = pf;\n        o2 = pl;",
        &[
            Netlist {
                model: &[],
                ends: ModelEnds::Well,
                kept: &[("pf", 2.0), ("pl", 128.0)],
                instances: &[
                    (&[], InstanceEnds::Runs(&[2.0, 128.0])),
                    (&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 128.0])),
                    (&[("qi", 9.0)], FCHK_9),
                ],
            },
            Netlist {
                model: &[("qi", 9.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 0.0), ("pl", 55.0)],
                instances: &[
                    (&[("qi", 2.0)], InstanceEnds::Runs(&[4.0, 128.0])),
                    (&[], FCHK_9),
                    (&[("qi", 3.0)], InstanceEnds::Runs(&[6.0, 192.0])),
                ],
            },
            Netlist {
                model: &[("qi", 2.0)],
                ends: ModelEnds::Well,
                kept: &[("pf", 4.0), ("pl", 128.0)],
                instances: &[(&[], InstanceEnds::Runs(&[4.0, 128.0])), (&[("qi", 9.0)], FCHK_9)],
            },
        ],
    ),
];

/// What reads a value that a `$fatal` which was taken out stopped is not worked out
/// either. A `$fatal` in a value that is kept with the instance is taken out of the
/// set-up of the model ([`const_function_fatal_places`]): the working out of that
/// parameter stops there and the model keeps zero for it. Where the set-up of the model
/// comes to such a `$fatal`, the default value of a later parameter that reads the
/// parameter, itself or through other parameters, is not worked out in that set-up, and
/// the model keeps zero for it as well; so it is for a bound and an excluded value that
/// read it, for a local parameter, a parameter of the instance, an integer, an element of
/// an array and a parameter of a named block, for a function that reads it in its
/// statements, and where the `$fatal` stands in a bound of the parameter. A parameter is
/// stopped, for what reads it, where the set-up of the model did not work its value or
/// its range out to the end, at such a `$fatal` or at a read of a stopped value: the
/// model keeps the value that its line gives for it, or zero, and what reads it is not
/// worked out (`pf` in `sg`, `pr` in `sr`). A value of the line of the model whose range
/// is worked out to the end is a value like any other, also where its default value
/// would have read a stopped one, and what reads it is worked out (`pl` in `sc`). What
/// reads is by the way that the values of the model take, not by the text of the source:
/// a read in an arm that they do not take is none (`st`). A parameter that reads no such
/// parameter has the copy that it always had (`ps` in `ss`; the other element in `sa`
/// and `se`). The set-up of the instance is as it was: it works every value out with the
/// values of the instance and ends at the `$fatal` that it reaches.
///
/// For each netlist of [`STOPPED`] the set-up of the model returns, prints nothing and
/// sets no flag, also with `qi = 9` on the line of the model, where an instance with `qi =
/// 2` has the values of a model without it and one without `qi` ends its set-up with
/// "fchk 9"; a second set-up leaves every byte. Without `-s`, with it, and with `-O 0`.
/// Each netlist runs on a thread of its own ([`within`]): one that does not return within
/// 20 s fails the test, which stops there. (Before, the default value of the reader was
/// worked out from the zero: the loop of `fdbl` did not end and the set-up of the model
/// did not return, also where every instance gave a good `qi`.)
pub fn const_function_stopped() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (name, decls, stmts, _) in STOPPED {
        let outputs = if name == "se" { 3 } else { 2 };
        src += &netlist_module(name, STOPPED_FUNCTIONS, decls, stmts, outputs);
    }
    let mut wrong = Vec::new();
    let mut count = 0;
    'all: for (mode, compact, unoptimized) in
        [("", true, false), (" (-s)", false, false), (" (-O 0)", true, true)]
    {
        let root_file =
            dir.join(format!("openvaf_param_const_function_stopped_{compact}_{unoptimized}.va"));
        std::fs::write(&root_file, &src)?;
        let mut opts = crate::compile_opts(&root_file, compact);
        if unoptimized {
            opts.opt_lvl = openvaf::LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
        }
        let libs = crate::compile_and_load_modules_with(&opts);
        for (name, _, _, nets) in STOPPED {
            let desc = module(libs, name);
            for net in nets {
                let what = format!("{name}{mode} model {:?}", net.model);
                let Some((checks, found)) = within(SET_UP_LIMIT, move || netlist_wrong(desc, net))
                else {
                    count += 1;
                    wrong.push(format!("{what}: the set-ups did not return within 20 s"));
                    break 'all;
                };
                count += checks;
                wrong.extend(found.into_iter().map(|it| format!("{what}: {it}")));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n")
    );
    Ok(())
}
