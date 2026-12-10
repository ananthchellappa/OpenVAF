//! Analog for-loops with a genvar (Verilog-AMS 2023, 3.5, 5.5.2, 5.9.3).
//!
//! A `for` whose initialization assigns a genvar is unrolled when the module is compiled:
//! the body is compiled once per pass with the genvar standing for its value. The compiled
//! module is the one with the passes written out by hand. So an analog operator has a state
//! of its own in every pass, and an event function a row of its own in the events table.
//!
//! [`analog_operator`] and [`event_functions`] hold a module with such loops against a twin
//! with the passes written out, [`macro_width`] sets the width of a bus and the bounds of a
//! loop with `-D`, [`instance`] instantiates a module with a loop on its bus port.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{osdi_str, EvalFlags, OsdiDescriptor, EVENT_CROSS, EVENT_TIMER};
use crate::{compile_and_load_modules, compile_and_load_modules_with, compile_opts};

fn module(libs: &'static [OsdiDescriptor], name: &str) -> &'static OsdiDescriptor {
    libs.iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == name)
        .unwrap_or_else(|| panic!("module {name} was compiled"))
}

// `ddt()` in a genvar loop (allowed, 4.5.15) and an `if` on the genvar: the RC line of four
// sections and its twin have the same descriptor and the same numbers, bit for bit. The
// index `n[i+1]` is out of range in the last pass, where the `if` rules it out.
pub fn analog_operator() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module gv_rc(a, n);
    inout a;
    inout [0:3] n;
    electrical a;
    electrical [0:3] n;
    parameter real r = 1k, c = 10p;
    genvar i;
    analog begin
        I(a, n[0]) <+ V(a, n[0])/r;
        for (i = 0; i < 4; i = i + 1) begin
            I(n[i]) <+ ddt(c*(i + 1)*V(n[i]));
            if (i < 3)
                I(n[i], n[i+1]) <+ V(n[i], n[i+1])/r;
        end
    end
endmodule

module gv_rc_ref(a, n);
    inout a;
    inout [0:3] n;
    electrical a;
    electrical [0:3] n;
    parameter real r = 1k, c = 10p;
    analog begin
        I(a, n[0]) <+ V(a, n[0])/r;
        I(n[0]) <+ ddt(c*1*V(n[0]));
        I(n[0], n[1]) <+ V(n[0], n[1])/r;
        I(n[1]) <+ ddt(c*2*V(n[1]));
        I(n[1], n[2]) <+ V(n[1], n[2])/r;
        I(n[2]) <+ ddt(c*3*V(n[2]));
        I(n[2], n[3]) <+ V(n[2], n[3])/r;
        I(n[3]) <+ ddt(c*4*V(n[3]));
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_genvar_rc_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2);
        let (loops, twin) = (module(libs, "gv_rc"), module(libs, "gv_rc_ref"));
        // nodes, matrix entries and their flags, states
        assert_eq!(format!("{loops:?}"), format!("{twin:?}"), "compact={compact}");
        assert_eq!(loops.num_terminals, 5);
        assert_eq!(loops.num_nodes, 5, "a loop adds no node");

        // every residual and every matrix entry at a point where no two voltages are equal
        let numbers = |desc: &'static OsdiDescriptor| -> Result<Vec<(String, u64, u64)>> {
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            for (node, v) in ["a", "n[0]", "n[1]", "n[2]", "n[3]"]
                .into_iter()
                .zip([1.0, 0.8125, 0.59375, 0.3125, 0.109375])
            {
                sim.set_voltage(node, v);
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
            instance.load_dae(&model, &mut sim);
            let nodes: Vec<&str> = sim.nodes.iter().copied().collect();
            let mut res = Vec::new();
            for node in &nodes[1..] {
                let (resist, react) = sim.read_residual(node);
                res.push(((*node).to_owned(), resist.to_bits(), react.to_bits()));
            }
            for &(hi, lo) in &sim.jacobian_info {
                if hi == 0 || lo == 0 {
                    continue;
                }
                let (hi, lo) = (nodes[hi as usize], nodes[lo as usize]);
                let (resist, react) = sim.read_jacobian(hi, lo);
                res.push((format!("({hi}, {lo})"), resist.to_bits(), react.to_bits()));
            }
            let close = |val: f64, expected: f64| (val - expected).abs() <= 1e-12 * expected.abs();
            // the charge and the capacitance of every pass: c*(i + 1)
            for (i, v) in [0.8125, 0.59375, 0.3125, 0.109375].into_iter().enumerate() {
                let node = format!("n[{i}]");
                let c = 10e-12 * (i + 1) as f64;
                let (charge, cap) = (sim.read_residual(&node).1, sim.read_jacobian(&node, &node).1);
                assert!(close(charge, c * v), "compact={compact} charge of {node}: {charge:e}");
                assert!(close(cap, c), "compact={compact} capacitance at {node}: {cap:e}");
            }
            // 1 mS between neighbours, nothing between n[3] and a node behind it
            let (off, diag) =
                (sim.read_jacobian("n[2]", "n[3]").0, sim.read_jacobian("n[3]", "n[3]").0);
            assert!(close(off, -1e-3), "compact={compact} (n[2], n[3]): {off:e}");
            assert!(close(diag, 1e-3), "compact={compact} (n[3], n[3]): {diag:e}");
            Ok(res)
        };
        let (loops, twin) = (numbers(loops)?, numbers(twin)?);
        assert_eq!(loops.len(), 5 + 13, "compact={compact}");
        assert_eq!(loops, twin, "compact={compact}");
    }
    Ok(())
}

// Event functions in genvar loops ("It is allowed in the analog_for statements", 5.10.3.1):
// one row of the events table per pass, in the order of the passes, with the arguments of
// that pass. The trigger of a row runs the statement of its pass and no other.
pub fn event_functions() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module gv_ev(in, out);
    input [0:2] in;
    output out;
    electrical [0:2] in;
    electrical out;
    real cnt;
    genvar i;
    analog begin
        @(initial_step) cnt = 0;
        for (i = 0; i < 3; i = i + 1) begin
            @(cross(V(in[i]) - 0.25*(i + 1), +1, 1e-12))
                cnt = cnt + pow(10, i);
        end
        for (i = 1; i <= 2; i = i + 1)
            @(timer(0.5e-6*i))
                cnt = cnt + 1000*i;
        I(out) <+ cnt;
    end
endmodule

module gv_ev_ref(in, out);
    input [0:2] in;
    output out;
    electrical [0:2] in;
    electrical out;
    real cnt;
    analog begin
        @(initial_step) cnt = 0;
        @(cross(V(in[0]) - 0.25*1, +1, 1e-12))
            cnt = cnt + pow(10, 0);
        @(cross(V(in[1]) - 0.25*2, +1, 1e-12))
            cnt = cnt + pow(10, 1);
        @(cross(V(in[2]) - 0.25*3, +1, 1e-12))
            cnt = cnt + pow(10, 2);
        @(timer(0.5e-6*1))
            cnt = cnt + 1000*1;
        @(timer(0.5e-6*2))
            cnt = cnt + 1000*2;
        I(out) <+ cnt;
    end
endmodule
"#;
    let vin = [0.5, 1.5, 2.5];
    // (kind, number of arguments, arguments given, values of the given arguments, what the
    // statement of the pass adds)
    let expected_events: [(u32, u32, u32, &[f64], f64); 5] = [
        (EVENT_CROSS, 5, 0b00111, &[vin[0] - 0.25, 1.0, 1e-12], 1.0),
        (EVENT_CROSS, 5, 0b00111, &[vin[1] - 0.5, 1.0, 1e-12], 10.0),
        (EVENT_CROSS, 5, 0b00111, &[vin[2] - 0.75, 1.0, 1e-12], 100.0),
        (EVENT_TIMER, 4, 0b0001, &[0.5e-6], 1000.0),
        (EVENT_TIMER, 4, 0b0001, &[1e-6], 2000.0),
    ];
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_genvar_ev_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2);
        for name in ["gv_ev", "gv_ev_ref"] {
            let desc = module(libs, name);
            let events = desc.events();
            assert_eq!(events.len(), expected_events.len(), "{name} compact={compact}");
            for (i, (event, (kind, num_args, given, ..))) in
                events.iter().zip(expected_events).enumerate()
            {
                assert_eq!(event.kind, kind, "{name} compact={compact} event {i}");
                assert_eq!(event.num_args, num_args, "{name} compact={compact} event {i}");
                assert_eq!(event.args_given, given, "{name} compact={compact} event {i}");
            }
            // no slot is shared between two passes
            let mut slots: Vec<u32> = events
                .iter()
                .flat_map(|e| (0..e.num_args).map(|arg| e.args_offset + 8 * arg))
                .chain(events.iter().map(|e| e.trigger_offset))
                .collect();
            slots.sort_unstable();
            slots.dedup();
            assert_eq!(slots.len(), 3 * 5 + 2 * 4 + 5, "{name} compact={compact}");

            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            let instance = instance;
            for (i, v) in vin.into_iter().enumerate() {
                sim.set_voltage(&format!("in[{i}]"), v);
            }
            // the count after an initial step with the triggers of `set` raised
            let mut eval = |set: &[usize]| {
                for i in 0..events.len() {
                    instance.set_event_trigger(i, i32::from(set.contains(&i)));
                }
                sim.clear();
                let flags = EvalFlags::INITIAL_STEP
                    | EvalFlags::ANALYSIS_TRAN
                    | EvalFlags::SCHEDULES_EVENTS;
                instance.eval(&model, &mut sim, flags);
                instance.load_dae(&model, &mut sim);
                sim.read_residual("out").0
            };
            assert_eq!(eval(&[]), 0.0, "{name} compact={compact} no trigger");
            // eval stores the arguments of every pass
            for (i, (event, (.., args, _))) in events.iter().zip(expected_events).enumerate() {
                for (arg, expected) in args.iter().enumerate() {
                    let val = instance.read_f64(event.args_offset + 8 * arg as u32);
                    assert_eq!(val, *expected, "{name} compact={compact} event {i} arg {arg}");
                }
            }
            for (i, (.., adds)) in expected_events.into_iter().enumerate() {
                assert_eq!(eval(&[i]), adds, "{name} compact={compact} trigger {i}");
            }
            assert_eq!(eval(&[0, 1, 2, 3, 4]), 3111.0, "{name} compact={compact} all triggers");
        }
    }
    Ok(())
}

// A module is compiled once and its nodes are fixed in the descriptor: the width of a bus
// and the bounds of a loop are known when the module is compiled. A macro can set them
// (`-D W=6`), a parameter cannot. This is the N-bit DAC of 5.5.2 without its transition().
pub fn macro_width() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
`ifndef W
`define W 4
`endif
module gv_dac(out, in, clk);
    output out;
    input [0:`W-1] in;
    input clk;
    electrical out, clk;
    electrical [0:`W-1] in;
    parameter real fullscale = 1.0, vth = 0.5;
    real aout;
    genvar i;
    analog begin
        @(cross(V(clk) - vth, +1, 1p)) begin
            aout = 0;
            for (i = `W - 1; i >= 0; i = i - 1) begin
                if (V(in[i]) > vth) begin
                    aout = aout + fullscale/pow(2, `W - i);
                end
            end
        end
        I(out) <+ aout;
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for (width, defines) in [(4u32, vec![]), (6, vec!["W=6".to_owned()])] {
        let root_file = tmp_dir.join(format!("openvaf_genvar_dac_{width}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let mut opts = compile_opts(&root_file, false);
        opts.defines = defines;
        let libs = compile_and_load_modules_with(&opts);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        // out, in[0] .. in[W-1], clk
        assert_eq!(desc.num_terminals, width + 2, "W={width}");
        let events = desc.events();
        assert_eq!(events.len(), 1, "W={width}: the loop stands in the statement of one event");

        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;
        // in[i] has the weight 2^i / 2^W
        for code in [0u32, 1, 5, (1 << width) - 2, (1 << width) - 1] {
            for bit in 0..width {
                sim.set_voltage(&format!("in[{bit}]"), f64::from((code >> bit) & 1));
            }
            instance.set_event_trigger(0, 1);
            sim.clear();
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS);
            instance.load_dae(&model, &mut sim);
            let expected = f64::from(code) / f64::from(1u32 << width);
            assert_eq!(sim.read_residual("out").0, expected, "W={width} code {code}");
        }
    }
    Ok(())
}

// A module with a loop on its bus port that other modules instantiate. An instance is
// flattened as text before the loops are unrolled: a bit of the port that a genvar or a
// constant expression selects is the bit of the bus that the parent connects to the port,
// as a bit that an integer literal selects is. It is no bit of a bus of the parent that
// has the name of the port (`n` in `gv_top`). The port is connected to a whole bus, to a
// part of one in either direction, to a bus with negative indices, and through the port of
// an instance in between. Every parent and its twin, which instantiates the module with
// the passes written out, have the same descriptor and the same numbers, bit for bit.
pub fn instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
`define W 3
module gv_line(a, n);
    inout a;
    inout [0:`W-1] n;
    electrical a;
    electrical [0:`W-1] n;
    parameter real r = 1k;
    genvar i;
    analog begin
        for (i = 0; i < `W; i = i + 1) begin
            I(a, n[i]) <+ V(a, n[i])/(r*(i + 1));
            if (i < `W - 1)
                I(n[i], n[i+1]) <+ ddt(1p*(i + 1)*V(n[i], n[i+1]));
        end
        I(n[0], n[`W-1]) <+ 1u*V(n[0], n[`W-1]);
    end
endmodule

module gv_line_ref(a, n);
    inout a;
    inout [0:2] n;
    electrical a;
    electrical [0:2] n;
    parameter real r = 1k;
    analog begin
        I(a, n[0]) <+ V(a, n[0])/(r*1);
        I(n[0], n[1]) <+ ddt(1p*1*V(n[0], n[1]));
        I(a, n[1]) <+ V(a, n[1])/(r*2);
        I(n[1], n[2]) <+ ddt(1p*2*V(n[1], n[2]));
        I(a, n[2]) <+ V(a, n[2])/(r*3);
        I(n[0], n[2]) <+ 1u*V(n[0], n[2]);
    end
endmodule

module gv_top(p, q, n);
    inout p;
    inout [0:2] q, n;
    electrical p;
    electrical [0:2] q, n;
    gv_line #(.r(2k)) x1(p, q);
    gv_line x2(p, n[2:0]);
    analog I(n[0], n[1]) <+ 1n*V(n[0], n[1]);
endmodule

module gv_top_ref(p, q, n);
    inout p;
    inout [0:2] q, n;
    electrical p;
    electrical [0:2] q, n;
    gv_line_ref #(.r(2k)) x1(p, q);
    gv_line_ref x2(p, n[2:0]);
    analog I(n[0], n[1]) <+ 1n*V(n[0], n[1]);
endmodule

module gv_parts(p, q);
    inout p;
    inout [7:0] q;
    electrical p;
    electrical [7:0] q;
    electrical [-4:-2] m;
    gv_line x1(p, q[5:7]);
    gv_line #(.r(3k)) x2(q[4], m);
    analog I(q[3], q[2]) <+ 1n*V(q[3], q[2]);
endmodule

module gv_parts_ref(p, q);
    inout p;
    inout [7:0] q;
    electrical p;
    electrical [7:0] q;
    electrical [-4:-2] m;
    gv_line_ref x1(p, q[5:7]);
    gv_line_ref #(.r(3k)) x2(q[4], m);
    analog I(q[3], q[2]) <+ 1n*V(q[3], q[2]);
endmodule

module gv_mid(p, b);
    inout p;
    inout [0:3] b;
    electrical p;
    electrical [0:3] b;
    electrical [0:2] t;
    genvar j;
    gv_line x1(p, b[1:3]);
    gv_line #(.r(5k)) x2(p, t);
    analog begin
        for (j = 0; j < 3; j = j + 1)
            I(b[j+1], t[j]) <+ 1u*(j + 1)*V(b[j+1], t[j]);
    end
endmodule

module gv_mid_ref(p, b);
    inout p;
    inout [0:3] b;
    electrical p;
    electrical [0:3] b;
    electrical [0:2] t;
    gv_line_ref x1(p, b[1:3]);
    gv_line_ref #(.r(5k)) x2(p, t);
    analog begin
        I(b[1], t[0]) <+ 1u*1*V(b[1], t[0]);
        I(b[2], t[1]) <+ 1u*2*V(b[2], t[1]);
        I(b[3], t[2]) <+ 1u*3*V(b[3], t[2]);
    end
endmodule

module gv_outer(p, q);
    inout p;
    inout [5:0] q;
    electrical p;
    electrical [5:0] q;
    gv_mid m1(p, q[4:1]);
    analog I(q[5], q[0]) <+ 1n*V(q[5], q[0]);
endmodule

module gv_outer_ref(p, q);
    inout p;
    inout [5:0] q;
    electrical p;
    electrical [5:0] q;
    gv_mid_ref m1(p, q[4:1]);
    analog I(q[5], q[0]) <+ 1n*V(q[5], q[0]);
endmodule
"#;
    let close = |val: f64, expected: f64| (val - expected).abs() <= 1e-12 * expected.abs();
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_genvar_inst_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 10);

        // every residual and every matrix entry, by the names of the nodes, at a point
        // where no two voltages are equal
        let numbers = |name: &str| -> Result<Vec<(String, u64, u64)>> {
            let desc = module(libs, name);
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            let nodes: Vec<&str> = sim.nodes.iter().copied().collect();
            for (k, node) in nodes.iter().enumerate().skip(1) {
                sim.set_voltage(node, 1.0 - 0.0625 * k as f64);
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
            instance.load_dae(&model, &mut sim);
            let mut res = Vec::new();
            for node in &nodes[1..] {
                let (resist, react) = sim.read_residual(node);
                res.push(((*node).to_owned(), resist.to_bits(), react.to_bits()));
            }
            for &(hi, lo) in &sim.jacobian_info {
                if hi == 0 || lo == 0 {
                    continue;
                }
                let (hi, lo) = (nodes[hi as usize], nodes[lo as usize]);
                let (resist, react) = sim.read_jacobian(hi, lo);
                res.push((format!("({hi}, {lo})"), resist.to_bits(), react.to_bits()));
            }
            Ok(res)
        };
        // the matrix entry (hi, lo): conductance and capacitance
        let entry = |numbers: &[(String, u64, u64)], hi: &str, lo: &str| {
            let name = format!("({hi}, {lo})");
            let (_, resist, react) = numbers
                .iter()
                .find(|(entry, ..)| *entry == name)
                .unwrap_or_else(|| panic!("compact={compact}: no matrix entry {name}"));
            (f64::from_bits(*resist), f64::from_bits(*react))
        };

        for (name, terminals, nodes) in [("gv_top", 7, 7), ("gv_parts", 9, 12), ("gv_outer", 7, 10)]
        {
            let (loops, twin) = (module(libs, name), module(libs, &format!("{name}_ref")));
            // nodes, matrix entries and their flags, states
            assert_eq!(format!("{loops:?}"), format!("{twin:?}"), "{name} compact={compact}");
            assert_eq!(loops.num_terminals, terminals, "{name} compact={compact}");
            assert_eq!(loops.num_nodes, nodes, "{name} compact={compact}: a loop adds no node");
            let (loops, twin) = (numbers(name)?, numbers(&format!("{name}_ref"))?);
            assert_eq!(loops, twin, "{name} compact={compact}");
        }

        // pass i of the loop: x1 is on bit i of q with r = 2k, x2 on bit 2 - i of n with
        // r = 1k. n[i+1] of x2 is bit 1 - i of n, n[`W-1] of x1 is q[2] and of x2 n[0].
        let top = numbers("gv_top")?;
        for i in 0..3 {
            let (q, n) = (format!("q[{i}]"), format!("n[{}]", 2 - i));
            let (gq, gn) = (entry(&top, "p", &q).0, entry(&top, "p", &n).0);
            let pass = (i + 1) as f64;
            assert!(close(gq, -1.0 / (2e3 * pass)), "compact={compact} (p, {q}): {gq:e}");
            assert!(close(gn, -1.0 / (1e3 * pass)), "compact={compact} (p, {n}): {gn:e}");
        }
        for (hi, lo, c) in [("q[0]", "q[1]", 1e-12), ("q[1]", "q[2]", 2e-12)] {
            let cap = entry(&top, hi, lo).1;
            assert!(close(cap, -c), "compact={compact} ({hi}, {lo}): {cap:e}");
        }
        for (hi, lo, c) in [("n[2]", "n[1]", 1e-12), ("n[1]", "n[0]", 2e-12)] {
            let cap = entry(&top, hi, lo).1;
            assert!(close(cap, -c), "compact={compact} ({hi}, {lo}): {cap:e}");
        }
        for (hi, lo) in [("q[0]", "q[2]"), ("n[2]", "n[0]")] {
            let g = entry(&top, hi, lo).0;
            assert!(close(g, -1e-6), "compact={compact} ({hi}, {lo}): {g:e}");
        }

        // bit i of the port is q[5 + i] in x1 and m[i - 4] in x2 of gv_parts
        let parts = numbers("gv_parts")?;
        for i in 0..3 {
            let (q, m) = (format!("q[{}]", 5 + i), format!("m[{}]", i - 4));
            let (gq, gm) = (entry(&parts, "p", &q).0, entry(&parts, "q[4]", &m).0);
            let pass = (i + 1) as f64;
            assert!(close(gq, -1.0 / (1e3 * pass)), "compact={compact} (p, {q}): {gq:e}");
            assert!(close(gm, -1.0 / (3e3 * pass)), "compact={compact} (q[4], {m}): {gm:e}");
        }

        // gv_outer connects b[0:3] of gv_mid to q[4:1], and gv_mid connects n[0:2] of its
        // x1 to b[1:3]: bit i of that port is q[3 - i]. b[j+1] of gv_mid is q[3 - j].
        let outer = numbers("gv_outer")?;
        for i in 0..3 {
            let (q, t) = (format!("q[{}]", 3 - i), format!("m1__t[{i}]"));
            let (gq, gt) = (entry(&outer, "p", &q).0, entry(&outer, "p", &t).0);
            let pass = (i + 1) as f64;
            assert!(close(gq, -1.0 / (1e3 * pass)), "compact={compact} (p, {q}): {gq:e}");
            assert!(close(gt, -1.0 / (5e3 * pass)), "compact={compact} (p, {t}): {gt:e}");
            let g = entry(&outer, &q, &t).0;
            assert!(close(g, -1e-6 * pass), "compact={compact} ({q}, {t}): {g:e}");
        }
    }
    Ok(())
}
