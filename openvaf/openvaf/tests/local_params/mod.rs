//! Local parameters (Verilog-AMS 2023, 3.4.5) and the parameters of named blocks (5.3.2).
//!
//! "IEEE Std 1364 Verilog local parameters, identified by the localparam keyword, are
//! identical to parameters except that they cannot directly be modified with the defparam
//! statement or by the ordered or named parameter value assignment, as described in 6.3.
//! Local parameters can be assigned constant expressions containing parameters, which can be
//! modified with defparam statements or module instance parameter value assignments." (3.4.5)
//!
//! "Parameters declared within a named block have local scope and cannot be assigned outside
//! the scope. Named and ordered parameter overrides at module instantiation can only affect
//! parameters declared at module scope." (5.3.2)
//!
//! Such a parameter is none that the simulator sees: it is not in the descriptor, so that a
//! netlist cannot set it. Its value is that of its expression, with the parameters as the
//! instance has them ([`hidden`]). A value outside of its range of values has no parameter
//! of the descriptor to be reported with: it is a fatal message with the name of the
//! parameter ([`out_of_range`]).
//!
//! "Local parameter declarations are not considered when assigning by order" (6.3.2): an
//! instantiation in another module assigns its values to the parameters around the local
//! ones ([`by_order`]).

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, record_log, take_log, EvalFlags, OsdiDescriptor, LOG_LVL_FATAL, PARA_KIND_INST,
    PARA_KIND_MASK, PARA_KIND_MODEL,
};

const SRC: &str = r#"`include "disciplines.vams"
module lp(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m from [0:inf);
    (* type = "instance" *) parameter real w = 1.0;
    localparam real twice = 2 * g;
    localparam real area = 3 * w;
    localparam integer n = 3;
    localparam string kind = "plain";
    localparam real lim = 4 * g from [0:1);
    (* type = "instance" *) parameter real k = 1.0 from [0:10];
    parameter real last = twice;
    real x;
    analog begin
        x = 0.0;
        begin : blk
            parameter real p = 5.0;
            x = p;
        end
        if (kind == "plain")
            I(a, b) <+ (twice + 10 * n + 100 * area + 1000 * x + 1e4 * last + 1e5 * lim + 1e6 * k)
                       * V(a, b) + ($param_given(twice) ? 1.0 : 0.0);
        else
            I(a, b) <+ 1e12 * V(a, b);
    end
endmodule

module lp_blk(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1.0;
    analog begin : top
        parameter real p = 2 * g exclude 4;
        I(a, b) <+ p * V(a, b);
    end
endmodule
"#;

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

fn close(val: f64, expected: f64) -> bool {
    (val - expected).abs() <= 1e-12 * expected.abs().max(1e-30)
}

/// The parameters as a netlist gives them: of the model and of the instance
#[derive(Default, Clone, Copy)]
struct Given {
    g: Option<f64>,
    w_model: Option<f64>,
    w_instance: Option<f64>,
    k_instance: Option<f64>,
}

impl Given {
    /// The current of `lp` from `a` to `b` at 1 V
    fn current(&self, desc: &'static OsdiDescriptor) -> Result<f64> {
        let model = desc.new_model();
        if let Some(g) = self.g {
            model.set_real_param(desc.param_id("g"), g);
        }
        if let Some(w) = self.w_model {
            model.set_real_param(desc.param_id("w"), w);
        }
        model.process_params()?;
        let mut instance = model.new_instance();
        if let Some(w) = self.w_instance {
            instance.set_real_param(desc.param_id("w"), w);
        }
        if let Some(k) = self.k_instance {
            instance.set_real_param(desc.param_id("k"), k);
        }
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
        instance.load_dae(&model, &mut sim);
        Ok(sim.read_residual("a").0)
    }

    /// What the standard gives: every local parameter from the parameters of this instance
    fn expected(&self) -> f64 {
        let g = self.g.unwrap_or(1e-3);
        let w = self.w_instance.or(self.w_model).unwrap_or(1.0);
        let k = self.k_instance.unwrap_or(1.0);
        let (twice, area, n, p, lim) = (2.0 * g, 3.0 * w, 3.0, 5.0, 4.0 * g);
        let last = twice;
        twice + 10.0 * n + 100.0 * area + 1000.0 * p + 1e4 * last + 1e5 * lim + 1e6 * k
    }
}

// The descriptor has the parameters that can be set and no other. The local ones have the
// value of their expression: from the parameters of the model, and from those of the
// instance where the instance has its own.
pub fn hidden() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_local_params_hidden_{compact}.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "lp");

        let params = desc.params();
        let mut names: Vec<_> =
            params.iter().map(|param| unsafe { osdi_str(*param.name) }).collect();
        names.sort_unstable();
        // $mfactor is a parameter of every instance
        let expected = ["$mfactor", "g", "k", "last", "w"];
        assert_eq!(names, expected, "compact={compact}: the parameters of lp");
        for (name, kind) in [
            ("g", PARA_KIND_MODEL),
            ("last", PARA_KIND_MODEL),
            ("w", PARA_KIND_INST),
            ("k", PARA_KIND_INST),
        ] {
            let param = &params[desc.param_id(name) as usize];
            assert_eq!(param.flags & PARA_KIND_MASK, kind, "kind of {name}");
            assert_eq!(param.num_alias, 0, "aliases of {name}");
        }
        assert_eq!(desc.num_instance_params, 3);
        assert!(desc.param_id("w") < 3 && desc.param_id("k") < 3);

        let names: Vec<_> =
            module(libs, "lp_blk").params().iter().map(|p| unsafe { osdi_str(*p.name) }).collect();
        assert_eq!(names, ["$mfactor", "g"], "compact={compact}: the parameters of lp_blk");

        let sets = [
            Given::default(),
            Given { g: Some(2e-3), ..Default::default() },
            Given { g: Some(0.2), ..Default::default() },
            Given { w_instance: Some(4.0), ..Default::default() },
            Given { w_model: Some(5.0), ..Default::default() },
            Given { w_model: Some(5.0), w_instance: Some(4.0), ..Default::default() },
            Given { k_instance: Some(10.0), ..Default::default() },
            Given {
                g: Some(0.125),
                w_model: Some(-2.0),
                w_instance: Some(0.5),
                k_instance: Some(0.0),
            },
        ];
        for (n, set) in sets.iter().enumerate() {
            let (i, i_exp) = (set.current(desc)?, set.expected());
            assert!(close(i, i_exp), "compact={compact} set {n}: {i:e} for {i_exp:e}");
        }

        // a parameter of the instance behind the local ones is reported by its own name
        let err = Given { k_instance: Some(11.0), ..Default::default() }.current(desc);
        let msg = format!("{:?}", err.expect_err("k = 11 is outside of [0:10]"));
        assert!(msg.contains("value supplied for parameter 'k' is out of bounds"), "{msg}");

        // two instances of one model, each with its own w
        let model = desc.new_model();
        model.process_params()?;
        let currents: Vec<f64> = [2.0, 7.0]
            .iter()
            .map(|&w| {
                let mut instance = model.new_instance();
                instance.set_real_param(desc.param_id("w"), w);
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0).unwrap();
                sim.set_voltage("a", 1.0);
                sim.set_voltage("b", 0.0);
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
                instance.load_dae(&model, &mut sim);
                sim.read_residual("a").0
            })
            .collect();
        for (i, w) in currents.iter().zip([2.0, 7.0]) {
            let i_exp = Given { w_instance: Some(w), ..Default::default() }.expected();
            assert!(close(*i, i_exp), "compact={compact} w={w}: {i:e} for {i_exp:e}");
        }
    }
    Ok(())
}

// A local parameter outside of its range of values stops the simulation with a message that
// names it.
pub fn out_of_range() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_local_params_range_{compact}.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);

        for (module_name, g, param) in
            [("lp", 0.25, "lim"), ("lp", 1e3, "lim"), ("lp_blk", 2.0, "top.p")]
        {
            let desc = module(libs, module_name);
            let model = desc.new_model();
            model.set_real_param(desc.param_id("g"), g);
            record_log();
            let res = model.process_params().and_then(|()| {
                let mut instance = model.new_instance();
                instance.mock_simulation(&model, desc.num_terminals, 300.0).map(|_| ())
            });
            let log = take_log();
            let at = format!("compact={compact} {module_name} g={g}");
            let err = res.expect_err(&format!("{at}: {param} is outside of its range"));
            assert_eq!(err.to_string(), "Verilog-A $fatal was called", "{at}");
            let expected = format!("local parameter {param} is out of bounds\n");
            let found: Vec<_> = log.iter().filter(|msg| msg.msg == expected).collect();
            assert_eq!(found.len(), 1, "{at}: one message '{expected}' in {log:?}");
            assert_eq!(found[0].lvl, LOG_LVL_FATAL, "{at}: the level of the message");
        }

        // inside of the range nothing is reported
        for (module_name, g) in [("lp", 0.2), ("lp", 0.0), ("lp_blk", 1.0), ("lp_blk", 3.0)] {
            let desc = module(libs, module_name);
            let model = desc.new_model();
            model.set_real_param(desc.param_id("g"), g);
            model.process_params()?;
            let mut instance = model.new_instance();
            instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        }
    }
    Ok(())
}

// An instantiation that assigns by order skips the local parameter between g and h: with it
// counted, the second value would be that of twice.
pub fn by_order() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module lp_leaf(a, b);
    inout a, b;
    electrical a, b;
    parameter real g = 1m;
    localparam real twice = 2 * g;
    parameter real h = 1.0;
    analog I(a, b) <+ (twice + h) * V(a, b);
endmodule

module lp_top(a, b);
    inout a, b;
    electrical a, b;
    parameter real s = 3.0;
    lp_leaf #(2m, s) x1(a, b);
    lp_leaf #(.h(10.0), .g(0.5)) x2(a, b);
    lp_leaf x3(a, b);
endmodule
"#;

    for compact in [true, false] {
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_local_params_order_{compact}.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = module(libs, "lp_top");
        let mut names: Vec<_> =
            desc.params().iter().map(|param| unsafe { osdi_str(*param.name) }).collect();
        names.sort_unstable();
        assert!(names.iter().all(|name| !name.contains("twice")), "compact={compact}: {names:?}");

        for s in [3.0, -1.5] {
            let model = desc.new_model();
            model.set_real_param(desc.param_id("s"), s);
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 1.0);
            sim.set_voltage("b", 0.0);
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            let i = sim.read_residual("a").0;
            // x1: g = 2m, h = s; x2: g = 0.5, h = 10; x3: the defaults
            let i_exp = (2.0 * 2e-3 + s) + (2.0 * 0.5 + 10.0) + (2.0 * 1e-3 + 1.0);
            assert!(close(i, i_exp), "compact={compact} s={s}: {i:e} for {i_exp:e}");
        }
    }
    Ok(())
}
