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

use std::ffi::CStr;
use std::ptr;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, EvalFlags, OsdiDescriptor, OsdiInstance, OsdiModel, ACCESS_FLAG_INSTANCE,
    ACCESS_FLAG_READ, ACCESS_FLAG_SET, PARA_KIND_INST, PARA_KIND_MASK, PARA_KIND_MODEL,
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
