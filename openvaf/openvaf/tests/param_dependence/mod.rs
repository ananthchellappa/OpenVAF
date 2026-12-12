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

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, EvalFlags, OsdiDescriptor, PARA_KIND_INST, PARA_KIND_MASK, PARA_KIND_MODEL,
};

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
