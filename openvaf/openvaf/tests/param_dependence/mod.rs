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
    let opts = crate::compile_opts(root_file, compact);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| openvaf::compile(&opts)));
    match res {
        Ok(Ok(openvaf::CompilationTermination::FatalDiagnostic)) => None,
        Ok(Ok(openvaf::CompilationTermination::Compiled { .. })) => Some("compiled".to_owned()),
        Ok(Err(err)) => Some(format!("error: {err:#}")),
        Err(panic) => {
            let msg = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("no message");
            Some(format!("panic: {msg}"))
        }
    }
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
const FUNCTION_READS: [FunctionRead; 20] = [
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
            let library = format!("{stem}.osdi");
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
