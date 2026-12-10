//! Monitored events (`cross`, `above`, `timer`, `absdelta`).
//!
//! The compiler describes an event, the simulator schedules it. Every event function of an
//! event expression has an entry in the events table of the descriptor. Eval stores its
//! arguments for the simulator (as reals, in the order of the LRM) and runs the statement of
//! the event control only if the simulator set the trigger of one of its events. The compiled
//! module neither detects an event nor controls the time step.
//!
//! [`description`] checks what the compiled module does, [`scheduling`] is a small simulator
//! that uses nothing but the table to place a time point within the tolerance after every
//! crossing. A simulator that schedules events says so with `SCHEDULES_EVENTS` in the flags of
//! every evaluation; [`not_scheduled`] checks what a module with events reports without it.

use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Barrier;
use std::thread;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{
    osdi_str, record_log, take_log, EvalFlags, OsdiDescriptor, OsdiEvent, OsdiInstance, OsdiModel,
    EVENT_ABOVE, EVENT_ABSDELTA, EVENT_CROSS, EVENT_TIMER, LOG_LVL_WARN,
};
use crate::mock_sim::MockSimulation;
use crate::{compile_and_load_modules, compiles};

// With and without `-s`: the table, the stored arguments, and that only a trigger set by the
// simulator runs the statement of an event control (once, whichever of its events occur).
pub fn description() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module monitored_events(in, clk, out);
    inout in, clk, out;
    electrical in, clk, out;
    parameter real vth = 0.5;
    parameter real ttol = 1e-12;
    real held;
    integer count, edges, others;
    analog begin
        @(initial_step) begin
            held = -1.0;
            count = 0;
            edges = 0;
            others = 0;
        end
        // sample and hold
        @(cross(V(clk) - vth, +1, ttol, 1e-6)) begin
            held = V(in);
            count = count + 1;
        end
        // only the expression is given, two monitored events
        @(cross(V(clk) - vth) or cross(V(in), -1))
            edges = edges + 1;
        // asks for a time point only
        @(cross(V(in) - 2.0 * vth, -1, ttol))
            ;
        // global and monitored events
        @(initial_step or above(V(in) - 3.0, ttol) or timer(1e-9, 2e-9) or absdelta(V(in), 0.25))
            others = others + 1;
        I(out) <+ held + 10.0 * count + 1000.0 * edges + 100000.0 * others;
    end
endmodule
"#;
    // (kind, number of arguments, arguments given, values of the given arguments)
    let (clk, vin) = (0.75, 0.625);
    let expected_events: [(u32, u32, u32, &[f64]); 7] = [
        (EVENT_CROSS, 5, 0b01111, &[clk - 0.5, 1.0, 1e-12, 1e-6]),
        (EVENT_CROSS, 5, 0b00001, &[clk - 0.5]),
        (EVENT_CROSS, 5, 0b00011, &[vin, -1.0]),
        (EVENT_CROSS, 5, 0b00111, &[vin - 1.0, -1.0, 1e-12]),
        (EVENT_ABOVE, 4, 0b0011, &[vin - 3.0, 1e-12]),
        (EVENT_TIMER, 4, 0b0011, &[1e-9, 2e-9]),
        (EVENT_ABSDELTA, 5, 0b00011, &[vin, 0.25]),
    ];
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;

    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_monitored_events_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let events = desc.events();
        assert_eq!(events.len(), expected_events.len(), "compact={compact}");
        for (i, (event, (kind, num_args, given, _))) in
            events.iter().zip(expected_events).enumerate()
        {
            assert_eq!(event.kind, kind, "compact={compact} event {i}");
            assert_eq!(event.num_args, num_args, "compact={compact} event {i}");
            assert_eq!(event.args_given, given, "compact={compact} event {i}");
        }
        // no slot is shared
        let mut slots: Vec<u32> = events
            .iter()
            .flat_map(|e| (0..e.num_args).map(|arg| e.args_offset + 8 * arg))
            .chain(events.iter().map(|e| e.trigger_offset))
            .collect();
        slots.sort_unstable();
        slots.dedup();
        assert_eq!(slots.len(), 4 * 5 + 2 * 4 + 5 + 7, "compact={compact}");

        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;
        sim.set_voltage("clk", clk);
        sim.set_voltage("in", vin);
        // residual of `out` and its derivative by V(in) with the triggers of `set` raised
        let eval = |sim: &mut MockSimulation, flags: EvalFlags, set: &[usize]| {
            for i in 0..events.len() {
                instance.set_event_trigger(i, i32::from(set.contains(&i)));
            }
            sim.clear();
            let flags = flags | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS;
            instance.eval(&model, sim, flags);
            instance.load_dae(&model, sim);
            (sim.read_residual("out").0, sim.read_jacobian("out", "in").0)
        };

        // the initial step sets held = -1 and others = 1
        let initial = eval(&mut sim, EvalFlags::INITIAL_STEP, &[]);
        assert_eq!(initial, (99999.0, 0.0), "compact={compact} initial step");
        // eval stores the arguments, it never writes a trigger
        for (i, (event, (.., args))) in events.iter().zip(expected_events).enumerate() {
            for (arg, expected) in args.iter().enumerate() {
                let val = instance.read_f64(event.args_offset + 8 * arg as u32);
                assert_eq!(val, *expected, "compact={compact} event {i} argument {arg}");
            }
            assert_eq!(instance.read_i32(event.trigger_offset), 0, "event {i}");
        }
        instance.accept(&model, 0.0, 0.0);

        // the clock is above the threshold, but the model does not decide that it crossed
        sim.abstime = 1e-9;
        sim.dt = 1e-9;
        let idle = eval(&mut sim, EvalFlags::empty(), &[]);
        assert_eq!(idle, (99999.0, 0.0), "compact={compact} no trigger");
        // the simulator does: the input is sampled in this evaluation
        let sampled = eval(&mut sim, EvalFlags::empty(), &[0]);
        assert_eq!(sampled, (100010.625, 1.0), "compact={compact} sample");
        assert_eq!(instance.read_i32(events[0].trigger_offset), 1, "compact={compact}");
        // a point that is not accepted leaves no trace
        let rejected = eval(&mut sim, EvalFlags::empty(), &[]);
        assert_eq!(rejected, (99999.0, 0.0), "compact={compact} rejected");

        // (triggers, residual of an evaluation that starts from the initial state with -s,
        // and without -s, where initial_step is active in every evaluation and nothing is kept)
        let from_initial: [(&[usize], f64, f64); 8] = [
            (&[1], 100999.0, 100999.0),
            (&[2], 100999.0, 100999.0),
            // the statement of an event control runs once
            (&[1, 2], 100999.0, 100999.0),
            // an empty statement
            (&[3], 99999.0, 99999.0),
            (&[4], 199999.0, 99999.0),
            (&[5], 199999.0, 99999.0),
            (&[6], 199999.0, 99999.0),
            (&[0, 2, 5], 201010.625, 101010.625),
        ];
        for (set, full, no_state) in from_initial {
            let expected = if compact { no_state } else { full };
            let res = eval(&mut sim, EvalFlags::empty(), set).0;
            assert_eq!(res, expected, "compact={compact} triggers {set:?}");
        }
        if compact {
            continue;
        }
        // an accepted event is kept
        eval(&mut sim, EvalFlags::empty(), &[0]);
        instance.accept(&model, 1e-9, 1e-9);
        sim.abstime = 2e-9;
        sim.set_voltage("in", 0.25);
        let kept = eval(&mut sim, EvalFlags::empty(), &[]);
        assert_eq!(kept, (100010.625, 0.0), "-s, kept");
        let again = eval(&mut sim, EvalFlags::empty(), &[0, 1]);
        assert_eq!(again, (101020.25, 1.0), "-s, second sample");
    }
    Ok(())
}

// A null argument ("two adjacent commas", Verilog-AMS LRM 2.4 Syntax 5-13) is an argument that
// was not given: its bit in `args_given` is clear, so the simulator does not read its slot and
// applies the default. Trailing null arguments mean the same as leaving them off. Only the
// optional arguments before `enable` of the four event functions may be null.
pub fn null_arguments() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module null_arguments(in, out);
    inout in, out;
    electrical in, out;
    parameter real vth = 0.5;
    parameter integer en = 1;
    integer n;
    analog begin
        @(initial_step) n = 0;
        // cross(expr, dir, time_tol, expr_tol, enable)
        @(cross(V(in) - vth, , 1e-12)) n = n + 1;
        @(cross(V(in) - vth, +1, , , en)) n = n + 1;
        @(cross(V(in) - vth, , , , en)) n = n + 1;
        @(cross(V(in) - vth, -1, , 1e-6)) n = n + 1;
        @(cross(V(in) - vth)) n = n + 1;
        @(cross(V(in) - vth, , )) n = n + 1;
        @(cross(V(in) - vth, , , )) n = n + 1;
        @(cross(V(in) - vth, +1, 1e-12)) n = n + 1;
        @(cross(V(in) - vth, +1, 1e-12, )) n = n + 1;
        // above(expr, time_tol, expr_tol, enable)
        @(above(V(in) - vth, , , en)) n = n + 1;
        @(above(V(in) - vth, , 1e-6)) n = n + 1;
        @(above(V(in) - vth, 1e-12)) n = n + 1;
        @(above(V(in) - vth, 1e-12, )) n = n + 1;
        // timer(start_time, period, time_tol, enable)
        @(timer(1e-6, , 1e-12)) n = n + 1;
        @(timer(1e-6, , , en)) n = n + 1;
        @(timer(1e-6, 2e-6, , en)) n = n + 1;
        @(timer(1e-6)) n = n + 1;
        @(timer(1e-6, , )) n = n + 1;
        // absdelta(expr, delta, time_tol, expr_tol, enable)
        @(absdelta(V(in), 0.25, , 1e-6)) n = n + 1;
        @(absdelta(V(in), 0.25, , , en)) n = n + 1;
        @(absdelta(V(in), 0.25, 1e-12, , en)) n = n + 1;
        @(absdelta(V(in), 0.25)) n = n + 1;
        @(absdelta(V(in), 0.25, , )) n = n + 1;
        I(out) <+ n;
    end
endmodule
"#;
    let vin = 0.625;
    let e = vin - 0.5;
    // (kind, number of argument slots, arguments given, the slots: `None` was not given)
    let expected_events: [(u32, u32, u32, &[Option<f64>]); 23] = [
        (EVENT_CROSS, 5, 0b00101, &[Some(e), None, Some(1e-12), None, None]),
        (EVENT_CROSS, 5, 0b10011, &[Some(e), Some(1.0), None, None, Some(1.0)]),
        (EVENT_CROSS, 5, 0b10001, &[Some(e), None, None, None, Some(1.0)]),
        (EVENT_CROSS, 5, 0b01011, &[Some(e), Some(-1.0), None, Some(1e-6), None]),
        (EVENT_CROSS, 5, 0b00001, &[Some(e), None, None, None, None]),
        (EVENT_CROSS, 5, 0b00001, &[Some(e), None, None, None, None]),
        (EVENT_CROSS, 5, 0b00001, &[Some(e), None, None, None, None]),
        (EVENT_CROSS, 5, 0b00111, &[Some(e), Some(1.0), Some(1e-12), None, None]),
        (EVENT_CROSS, 5, 0b00111, &[Some(e), Some(1.0), Some(1e-12), None, None]),
        (EVENT_ABOVE, 4, 0b1001, &[Some(e), None, None, Some(1.0)]),
        (EVENT_ABOVE, 4, 0b0101, &[Some(e), None, Some(1e-6), None]),
        (EVENT_ABOVE, 4, 0b0011, &[Some(e), Some(1e-12), None, None]),
        (EVENT_ABOVE, 4, 0b0011, &[Some(e), Some(1e-12), None, None]),
        (EVENT_TIMER, 4, 0b0101, &[Some(1e-6), None, Some(1e-12), None]),
        (EVENT_TIMER, 4, 0b1001, &[Some(1e-6), None, None, Some(1.0)]),
        (EVENT_TIMER, 4, 0b1011, &[Some(1e-6), Some(2e-6), None, Some(1.0)]),
        (EVENT_TIMER, 4, 0b0001, &[Some(1e-6), None, None, None]),
        (EVENT_TIMER, 4, 0b0001, &[Some(1e-6), None, None, None]),
        (EVENT_ABSDELTA, 5, 0b01011, &[Some(vin), Some(0.25), None, Some(1e-6), None]),
        (EVENT_ABSDELTA, 5, 0b10011, &[Some(vin), Some(0.25), None, None, Some(1.0)]),
        (EVENT_ABSDELTA, 5, 0b10111, &[Some(vin), Some(0.25), Some(1e-12), None, Some(1.0)]),
        (EVENT_ABSDELTA, 5, 0b00011, &[Some(vin), Some(0.25), None, None, None]),
        (EVENT_ABSDELTA, 5, 0b00011, &[Some(vin), Some(0.25), None, None, None]),
    ];
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;

    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_null_arguments_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let events = desc.events();
        assert_eq!(events.len(), expected_events.len(), "compact={compact}");
        for (i, (event, (kind, num_args, given, args))) in
            events.iter().zip(expected_events).enumerate()
        {
            assert_eq!(event.kind, kind, "compact={compact} event {i}");
            assert_eq!(event.num_args, num_args, "compact={compact} event {i}");
            assert_eq!(event.args_given, given, "compact={compact} event {i}");
            // the bits of `args_given` are those of the arguments that are not null
            let not_null =
                args.iter().enumerate().map(|(arg, val)| u32::from(val.is_some()) << arg);
            assert_eq!(given, not_null.sum::<u32>(), "event {i}");
        }

        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;
        sim.set_voltage("in", vin);
        // residual of `out`: the number of event statements that ran
        let eval = |sim: &mut MockSimulation, set: &[usize]| {
            for i in 0..events.len() {
                instance.set_event_trigger(i, i32::from(set.contains(&i)));
            }
            sim.clear();
            let flags =
                EvalFlags::INITIAL_STEP | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS;
            instance.eval(&model, sim, flags);
            instance.load_dae(&model, sim);
            sim.read_residual("out").0
        };

        assert_eq!(eval(&mut sim, &[]), 0.0, "compact={compact} no trigger");
        // eval stores the arguments that were given; one that was not is stored as 0
        for (i, (event, (.., args))) in events.iter().zip(expected_events).enumerate() {
            for (arg, expected) in args.iter().enumerate() {
                let val = instance.read_f64(event.args_offset + 8 * arg as u32);
                assert_eq!(val, expected.unwrap_or(0.0), "compact={compact} event {i} arg {arg}");
            }
        }
        // an event with null arguments is an event like any other
        for i in 0..events.len() {
            assert_eq!(eval(&mut sim, &[i]), 1.0, "compact={compact} trigger {i}");
        }
        let all: Vec<usize> = (0..events.len()).collect();
        assert_eq!(eval(&mut sim, &all), events.len() as f64, "compact={compact} all triggers");
    }

    // A null argument anywhere else is an error: (rejected, the same with the argument given)
    let cases = [
        // the expression (start time) of an event function
        ("@(cross(, +1)) n = 1;", "@(cross(V(in), +1)) n = 1;"),
        ("@(above(, 1e-12)) n = 1;", "@(above(V(in), 1e-12)) n = 1;"),
        ("@(timer(, 1e-9)) n = 1;", "@(timer(0.0, 1e-9)) n = 1;"),
        ("@(absdelta(, 0.25)) n = 1;", "@(absdelta(V(in), 0.25)) n = 1;"),
        // delta of absdelta
        ("@(absdelta(V(in), , 1e-12)) n = 1;", "@(absdelta(V(in), 0.25, 1e-12)) n = 1;"),
        // enable
        ("@(cross(V(in), 0, 1e-12, 1e-6, )) n = 1;", "@(cross(V(in), 0, 1e-12, 1e-6, 1)) n = 1;"),
        ("@(above(V(in), 1e-12, 1e-6, )) n = 1;", "@(above(V(in), 1e-12, 1e-6, 1)) n = 1;"),
        ("@(timer(0.0, 1e-9, 1e-12, )) n = 1;", "@(timer(0.0, 1e-9, 1e-12, 1)) n = 1;"),
        (
            "@(absdelta(V(in), 0.25, 1e-12, 1e-6, )) n = 1;",
            "@(absdelta(V(in), 0.25, 1e-12, 1e-6, 1)) n = 1;",
        ),
        // more positions than the function has arguments
        ("@(cross(V(in), , , , 1, )) n = 1;", "@(cross(V(in), , , , 1)) n = 1;"),
        ("@(above(V(in), , , , )) n = 1;", "@(above(V(in), , )) n = 1;"),
        ("@(timer(0.0, , 1e-12, 1, )) n = 1;", "@(timer(0.0, , 1e-12, 1)) n = 1;"),
        ("@(absdelta(V(in), 0.25, , , 1, , )) n = 1;", "@(absdelta(V(in), 0.25, , , 1)) n = 1;"),
        // other calls
        ("x = pow(V(in), , 2.0);", "x = pow(V(in), 2.0);"),
        ("x = pow(V(in), 2.0, , );", "x = pow(V(in), 2.0);"),
        ("x = transition(V(in), , 1e-9);", "x = transition(V(in), 0.0, 1e-9);"),
        ("x = twice(, V(in));", "x = twice(V(in));"),
        ("x = V(in, , out);", "x = V(in, out);"),
        ("$strobe(\"%g\", , x);", "$strobe(\"%g\", x);"),
        ("x = laplace_nd(V(in), , '{1.0, 1e-9});", "x = laplace_nd(V(in), '{1.0}, '{1.0, 1e-9});"),
    ];
    let module = |stmts: &str| {
        format!(
            r#"`include "disciplines.vams"
module null_argument_errors(in, out);
    inout in, out;
    electrical in, out;
    real x;
    integer n;
    analog function real twice;
        input a;
        real a;
        twice = 2.0 * a;
    endfunction
    analog begin
        x = 0.0;
        n = 0;
        {stmts}
        I(out) <+ x + n;
    end
endmodule
"#
        )
    };
    let root_file = tmp_dir.join("openvaf_null_argument_errors_test.va");
    for (rejected, _) in cases {
        std::fs::write(&root_file, module(rejected))?;
        assert!(!compiles(&root_file, false), "compiled: {rejected}");
    }
    // nothing but the null argument is wrong with them
    let given: Vec<&str> = cases.iter().map(|(_, given)| *given).collect();
    std::fs::write(&root_file, module(&given.join("\n        ")))?;
    assert!(compiles(&root_file, false), "the same statements without a null argument");

    // One comma behind the last argument of any other call is no null argument. It is
    // ignored, as it was before null arguments were parsed.
    let trailing_comma = [
        "x = pow(V(in), 3.0, ) + twice(V(in), ) + V(in, );",
        "x = x + transition(V(in), 0.0, 1e-9, );",
        "$strobe(\"%g\", x, );",
    ];
    std::fs::write(&root_file, module(&trailing_comma.join("\n        ")))?;
    assert!(compiles(&root_file, false), "one comma behind the last argument");
    // the call means what it means without the comma
    let root_file = tmp_dir.join("openvaf_null_arguments_trailing_comma_test.va");
    std::fs::write(&root_file, module(trailing_comma[0]))?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    sim.set_voltage("in", vin);
    sim.clear();
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
    instance.load_dae(&model, &mut sim);
    let (x, expected) = (sim.read_residual("out").0, vin.powi(3) + 2.0 * vin + vin);
    assert!((x - expected).abs() <= 1e-12, "pow(vin, 3) + twice(vin) + vin = {expected}, not {x}");
    Ok(())
}

/// Time tolerance a simulator picks if the module gives none
const DEFAULT_TIME_TOL: f64 = 1e-12;

/// What the simulator keeps for one event: its expression at the last accepted point
struct Watch {
    last: f64,
}

/// The arguments of a `cross` event as the simulator sees them
struct Cross {
    expr: f64,
    dir: f64,
    time_tol: f64,
    enabled: bool,
}

impl Cross {
    fn read(instance: &OsdiInstance, event: &OsdiEvent) -> Cross {
        assert_eq!(event.kind, EVENT_CROSS);
        let arg = |i: u32| {
            (i < event.num_args && event.args_given & (1 << i) != 0)
                .then(|| instance.read_f64(event.args_offset + 8 * i))
        };
        Cross {
            expr: arg(0).unwrap(),
            dir: arg(1).unwrap_or(0.0),
            time_tol: arg(2).filter(|tol| *tol > 0.0).unwrap_or(DEFAULT_TIME_TOL),
            enabled: arg(4).map_or(true, |enable| enable != 0.0),
        }
    }

    /// Did the expression cross zero in the requested direction since the last accepted point?
    fn crossed(&self, watch: &Watch) -> bool {
        let rising = watch.last < 0.0 && self.expr >= 0.0;
        let falling = watch.last > 0.0 && self.expr <= 0.0;
        self.enabled && ((rising && self.dir >= 0.0) || (falling && self.dir <= 0.0))
    }
}

/// Result of a transient run of the reference scheduler
struct Run {
    /// Times at which each event occurred
    occurred: Vec<Vec<f64>>,
    accepted: usize,
    rejected: usize,
}

/// A minimal transient analysis that schedules `cross` events using only the events table.
///
/// The input is an ideal source, so a time point is solved by one evaluation. After a point
/// is solved the scheduler looks for a sign change of each event expression since the last
/// accepted point. A crossing inside a step that is not longer than the time tolerance lies
/// within the tolerance before the new point: the event occurs there. The statement runs in
/// one more evaluation with the trigger set and is committed by accept. A crossing inside a
/// longer step rejects the point: the step is repeated up to just before the crossing, which
/// is estimated by linear interpolation, and is followed by a step of the tolerance.
fn simulate(
    desc: &'static OsdiDescriptor,
    model: &OsdiModel,
    instance: &OsdiInstance,
    sim: &mut MockSimulation,
    signal: impl Fn(f64) -> f64,
    tstop: f64,
    hmax: f64,
) -> Run {
    let events = desc.events();
    let solve = |sim: &mut MockSimulation, t: f64, dt: f64, flags: EvalFlags, fire: &[usize]| {
        for i in 0..events.len() {
            instance.set_event_trigger(i, i32::from(fire.contains(&i)));
        }
        sim.abstime = t;
        sim.dt = dt;
        sim.set_voltage("in", signal(t));
        sim.clear();
        // this simulator schedules the events of the table and says so in every evaluation
        instance.eval(model, sim, flags | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS);
        instance.load_dae(model, sim);
    };

    // operating point: no event can occur, the expressions are remembered
    solve(sim, 0.0, 0.0, EvalFlags::INITIAL_STEP, &[]);
    instance.accept(model, 0.0, 0.0);
    let mut watches: Vec<Watch> =
        events.iter().map(|event| Watch { last: Cross::read(instance, event).expr }).collect();

    let mut run = Run { occurred: vec![Vec::new(); events.len()], accepted: 0, rejected: 0 };
    let mut t = 0.0;
    // a point placed just before a crossing is followed by a step of the tolerance
    let mut next_step: Option<f64> = None;
    while t < tstop {
        let mut step = next_step.take().unwrap_or(hmax).min(tstop - t);
        loop {
            solve(sim, t + step, step, EvalFlags::empty(), &[]);
            let mut fire = Vec::new();
            let mut retry: Option<(f64, f64)> = None;
            for (i, (event, watch)) in events.iter().zip(&watches).enumerate() {
                let cross = Cross::read(instance, event);
                if !cross.crossed(watch) {
                    continue;
                }
                if step <= cross.time_tol {
                    fire.push(i);
                    continue;
                }
                // offset of the crossing from the last accepted point
                let estimate = step * watch.last / (watch.last - cross.expr);
                let target = if estimate <= cross.time_tol {
                    cross.time_tol
                } else {
                    estimate - 0.5 * cross.time_tol
                };
                if retry.map_or(true, |(earliest, _)| target < earliest) {
                    retry = Some((target, cross.time_tol));
                }
            }
            if let Some((target, time_tol)) = retry {
                assert!(target < step, "a retry must shorten the step");
                run.rejected += 1;
                step = target;
                next_step = Some(time_tol);
                continue;
            }

            // the point is accepted
            t += step;
            for (event, watch) in events.iter().zip(&mut watches) {
                watch.last = Cross::read(instance, event).expr;
            }
            if !fire.is_empty() {
                // the events occur at this point: run their statements
                solve(sim, t, step, EvalFlags::empty(), &fire);
                for &i in &fire {
                    run.occurred[i].push(t);
                }
                next_step = None;
            }
            instance.accept(model, t, step);
            run.accepted += 1;
            break;
        }
    }
    // leave the instance as after an ordinary evaluation of the last point
    solve(sim, t, 0.0, EvalFlags::empty(), &[]);
    run
}

// A simulator that knows nothing about the module but its events table places a time point
// within the time tolerance after every crossing, whatever its maximum step, and the
// statements of the events run exactly once per crossing.
pub fn scheduling() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module cross_scheduling(in, tup, nup, ndn, nany, noff);
    inout in, tup, nup, ndn, nany, noff;
    electrical in, tup, nup, ndn, nany, noff;
    parameter real vth = 0.6;
    parameter real ttol = 1e-12;
    real t_up;
    integer n_up, n_dn, n_any, n_off;
    analog begin
        @(initial_step) begin
            t_up = -1.0;
            n_up = 0;
            n_dn = 0;
            n_any = 0;
            n_off = 0;
        end
        @(cross(V(in) - vth, +1, ttol)) begin
            t_up = $abstime;
            n_up = n_up + 1;
        end
        @(cross(V(in) - vth, -1, ttol)) n_dn = n_dn + 1;
        // direction and tolerance are left to the simulator
        @(cross(V(in) - vth)) n_any = n_any + 1;
        @(cross(V(in) - vth, 0, ttol, 1e-3, 0)) n_off = n_off + 1;
        I(tup) <+ t_up;
        I(nup) <+ n_up;
        I(ndn) <+ n_dn;
        I(nany) <+ n_any;
        I(noff) <+ n_off;
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_events_scheduling_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    assert_eq!(desc.events().len(), 4);

    // 0.5 + 0.4 sin(2 pi f t) crosses 0.6 rising at (phi + k) / f and falling at (0.5 - phi + k) / f
    let (freq, tstop, time_tol) = (1e6, 5.1e-6, 1e-12);
    let signal = |t: f64| 0.5 + 0.4 * (2.0 * PI * freq * t).sin();
    let phi = 0.25f64.asin() / (2.0 * PI);
    let rising: Vec<f64> = (0..6).map(|k| (phi + f64::from(k)) / freq).collect();
    let falling: Vec<f64> = (0..5).map(|k| (0.5 - phi + f64::from(k)) / freq).collect();
    let mut any: Vec<f64> = rising.iter().chain(&falling).copied().collect();
    any.sort_by(f64::total_cmp);
    let expected = [rising.clone(), falling.clone(), any, Vec::new()];

    for hmax in [200e-9, 50e-9, 5e-9] {
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;
        let run = simulate(desc, &model, &instance, &mut sim, signal, tstop, hmax);

        for (i, (occurred, expected)) in run.occurred.iter().zip(&expected).enumerate() {
            assert_eq!(occurred.len(), expected.len(), "hmax={hmax} event {i}: {occurred:?}");
            for (t_event, t_cross) in occurred.iter().zip(expected) {
                let late = t_event - t_cross;
                assert!(
                    (0.0..=time_tol * 1.001).contains(&late),
                    "hmax={hmax} event {i}: occurred {late:e} s after the crossing at {t_cross:e}"
                );
            }
        }
        // the statements ran once per event and saw the time of the event
        let counts = ["nup", "ndn", "nany", "noff"].map(|node| sim.read_residual(node).0);
        assert_eq!(counts, [6.0, 5.0, 11.0, 0.0], "hmax={hmax}");
        assert_eq!(sim.read_residual("tup").0, *run.occurred[0].last().unwrap(), "hmax={hmax}");
        // locating a crossing costs a few steps, not a search with the smallest step
        let crossings = 11;
        assert!(run.rejected <= 6 * crossings, "hmax={hmax}: {} rejected points", run.rejected);
        let plain = (tstop / hmax).ceil() as usize;
        assert!(
            run.accepted <= plain + 8 * crossings,
            "hmax={hmax}: {} accepted points, {plain} without events",
            run.accepted
        );
    }
    Ok(())
}

// A simulator that reads a null argument as one that was not given schedules the event of
// `cross(expr, , time_tol)` at the time points of `cross(expr, 0, time_tol)`, and picks the
// tolerances itself where they are null.
pub fn null_arguments_scheduling() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module null_scheduling(in, nref, nnul, nup, noff);
    inout in, nref, nnul, nup, noff;
    electrical in, nref, nnul, nup, noff;
    parameter real vth = 0.6;
    parameter real ttol = 1e-12;
    integer n_ref, n_nul, n_up, n_off;
    analog begin
        @(initial_step) begin
            n_ref = 0;
            n_nul = 0;
            n_up = 0;
            n_off = 0;
        end
        // the reference: nothing is null
        @(cross(V(in) - vth, 0, ttol)) n_ref = n_ref + 1;
        // dir is null
        @(cross(V(in) - vth, , ttol)) n_nul = n_nul + 1;
        // both tolerances are null
        @(cross(V(in) - vth, +1, , , 1)) n_up = n_up + 1;
        @(cross(V(in) - vth, , , , 0)) n_off = n_off + 1;
        I(nref) <+ n_ref;
        I(nnul) <+ n_nul;
        I(nup) <+ n_up;
        I(noff) <+ n_off;
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_null_arguments_scheduling_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    let given: Vec<u32> = desc.events().iter().map(|event| event.args_given).collect();
    assert_eq!(given, [0b00111, 0b00101, 0b10011, 0b10001]);

    // 0.5 + 0.4 sin(2 pi f t) crosses 0.6 rising at (phi + k) / f and falling at (0.5 - phi + k) / f
    let (freq, tstop) = (1e6, 5.1e-6);
    let signal = |t: f64| 0.5 + 0.4 * (2.0 * PI * freq * t).sin();
    let phi = 0.25f64.asin() / (2.0 * PI);
    let rising: Vec<f64> = (0..6).map(|k| (phi + f64::from(k)) / freq).collect();
    let falling: Vec<f64> = (0..5).map(|k| (0.5 - phi + f64::from(k)) / freq).collect();
    let mut any: Vec<f64> = rising.iter().chain(&falling).copied().collect();
    any.sort_by(f64::total_cmp);
    let expected = [any.clone(), any, rising, Vec::new()];

    for hmax in [200e-9, 50e-9, 5e-9] {
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;
        let run = simulate(desc, &model, &instance, &mut sim, signal, tstop, hmax);

        for (i, (occurred, expected)) in run.occurred.iter().zip(&expected).enumerate() {
            assert_eq!(occurred.len(), expected.len(), "hmax={hmax} event {i}: {occurred:?}");
            for (t_event, t_cross) in occurred.iter().zip(expected) {
                let late = t_event - t_cross;
                assert!(
                    (0.0..=DEFAULT_TIME_TOL * 1.001).contains(&late),
                    "hmax={hmax} event {i}: occurred {late:e} s after the crossing at {t_cross:e}"
                );
            }
        }
        // a null direction is no direction: the same time points as the reference
        assert_eq!(run.occurred[1], run.occurred[0], "hmax={hmax}");
        let counts = ["nref", "nnul", "nup", "noff"].map(|node| sim.read_residual(node).0);
        assert_eq!(counts, [11.0, 11.0, 6.0, 0.0], "hmax={hmax}");
    }
    Ok(())
}

/// A module with events, one whose only event has an empty statement, and one without events
const NOT_SCHEDULED_SRC: &str = r#"`include "disciplines.vams"
module unscheduled_events(in, out);
    inout in, out;
    electrical in, out;
    parameter real vth = 0.5;
    integer n;
    analog begin
        @(initial_step) n = 0;
        @(cross(V(in) - vth, +1) or timer(1e-9)) n = n + 1;
        I(out) <+ n + V(in);
    end
endmodule

module time_point_only(in, out);
    inout in, out;
    electrical in, out;
    analog begin
        // asks for a time point only
        @(cross(V(in) - 0.5)) ;
        I(out) <+ V(in);
    end
endmodule

module without_events(in, out);
    inout in, out;
    electrical in, out;
    integer n;
    analog begin
        // global events are not in the events table
        @(initial_step or final_step) n = 3;
        I(out) <+ n + V(in);
    end
endmodule
"#;

/// What a module with events reports if it is evaluated without `SCHEDULES_EVENTS`
fn not_scheduled_msg(module: &str) -> String {
    format!(
        "module '{module}': this simulator does not schedule monitored events (cross, above, \
         timer, absdelta, named events); the statements they guard never run\n"
    )
}

/// Instances of one module on the mock simulator
struct Device {
    name: &'static str,
    model: OsdiModel,
    instances: Vec<(OsdiInstance, MockSimulation)>,
}

impl Device {
    fn new(desc: &'static OsdiDescriptor, instances: usize) -> Result<Device> {
        let model = desc.new_model();
        model.process_params()?;
        let mut device =
            Device { name: unsafe { osdi_str(desc.name) }, model, instances: Vec::new() };
        for _ in 0..instances {
            let mut instance = device.model.new_instance();
            let sim = instance.mock_simulation(&device.model, desc.num_terminals, 300.0)?;
            device.instances.push((instance, sim));
        }
        Ok(device)
    }

    /// Evaluates instance `i` with V(in) = `vin` and all its triggers set to `trigger`.
    /// Returns the residual of `out`.
    fn eval(&mut self, i: usize, flags: EvalFlags, vin: f64, trigger: bool) -> f64 {
        let (instance, sim) = &mut self.instances[i];
        for event in 0..instance.descriptor.events().len() {
            instance.set_event_trigger(event, i32::from(trigger));
        }
        sim.set_voltage("in", vin);
        sim.clear();
        let ret = instance.eval(&self.model, sim, flags | EvalFlags::ANALYSIS_TRAN);
        assert!(ret.is_empty(), "{}: eval returned {ret:?}", self.name);
        instance.load_dae(&self.model, sim);
        sim.read_residual("out").0
    }
}

// A simulator that does not schedule events never sets a trigger, so the statements of the
// events never run. A module with events says so when it is evaluated without
// SCHEDULES_EVENTS: once per module, as a warning through osdi_log that names the module and
// that the simulator can free (the mock simulator frees it). Then it goes on as before. With
// the flag it reports nothing, and a module without events never reports.
pub fn not_scheduled() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const EVALS: usize = 1000;
    let scheduled = EvalFlags::SCHEDULES_EVENTS;
    let not_scheduled = EvalFlags::empty();
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_events_not_scheduled_{compact}_test.va"));
        std::fs::write(&root_file, NOT_SCHEDULED_SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let device = |name: &str| {
            let desc = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == name).unwrap();
            Device::new(desc, 3)
        };
        let mut with_events = device("unscheduled_events")?;
        let mut time_point_only = device("time_point_only")?;
        let mut without_events = device("without_events")?;
        assert_eq!(with_events.model.descriptor.events().len(), 2, "compact={compact}");
        assert_eq!(time_point_only.model.descriptor.events().len(), 1, "compact={compact}");
        assert_eq!(without_events.model.descriptor.events().len(), 0, "compact={compact}");

        // A simulator that schedules events gets no report, however often it evaluates
        record_log();
        let initial = with_events.eval(0, scheduled | EvalFlags::INITIAL_STEP, 0.25, false);
        assert_eq!(initial, 0.25, "compact={compact}");
        for device in [&mut with_events, &mut time_point_only, &mut without_events] {
            for i in 0..3 {
                for _ in 0..EVALS {
                    device.eval(i, scheduled, 0.25, false);
                }
            }
        }
        let event = with_events.eval(0, scheduled | EvalFlags::INITIAL_STEP, 0.25, true);
        assert_eq!(event, 1.25, "compact={compact}: the statement of the event ran");
        let log = take_log();
        assert!(log.is_empty(), "compact={compact} with SCHEDULES_EVENTS: {log:?}");

        // One instance evaluated many times without the flag: exactly one message
        record_log();
        for _ in 0..EVALS {
            let res = with_events.eval(0, not_scheduled | EvalFlags::INITIAL_STEP, 0.25, false);
            // the module goes on as before: the triggers are clear, the statement does not run
            assert_eq!(res, initial, "compact={compact}");
        }
        let log = take_log();
        assert_eq!(log.len(), 1, "compact={compact} one instance, {EVALS} evaluations: {log:?}");
        assert_eq!(log[0].lvl, LOG_LVL_WARN, "compact={compact}");
        assert_eq!(log[0].handle, "foo", "compact={compact}");
        assert_eq!(log[0].msg, not_scheduled_msg("unscheduled_events"), "compact={compact}");
        assert!(log[0].msg.contains("does not schedule"));

        // The other instances of the module: it has reported, once per module
        record_log();
        for i in 0..3 {
            for _ in 0..EVALS {
                with_events.eval(i, not_scheduled, 0.25, false);
            }
        }
        // Nothing but the report depends on the flag: a trigger still runs the statement
        let event = with_events.eval(0, not_scheduled | EvalFlags::INITIAL_STEP, 0.25, true);
        assert_eq!(event, 1.25, "compact={compact}");
        // An evaluation with the flag in between does not make the module report again
        with_events.eval(1, scheduled, 0.25, false);
        with_events.eval(1, not_scheduled, 0.25, false);
        let log = take_log();
        assert!(log.is_empty(), "compact={compact} reported more than once per module: {log:?}");

        // Every module of the library reports for itself, also one whose event only asks
        // for a time point
        record_log();
        for i in 0..3 {
            for _ in 0..EVALS {
                assert_eq!(time_point_only.eval(i, not_scheduled, 0.25, false), 0.25);
            }
        }
        let log = take_log();
        assert_eq!(log.len(), 1, "compact={compact} time_point_only: {log:?}");
        assert_eq!(log[0].lvl, LOG_LVL_WARN, "compact={compact}");
        assert_eq!(log[0].msg, not_scheduled_msg("time_point_only"), "compact={compact}");

        // A module without events never reports
        record_log();
        for i in 0..3 {
            for _ in 0..EVALS {
                let flags = not_scheduled | EvalFlags::INITIAL_STEP;
                assert_eq!(without_events.eval(i, flags, 0.25, false), 3.25);
            }
        }
        let log = take_log();
        assert!(log.is_empty(), "compact={compact} module without events: {log:?}");
    }
    Ok(())
}

/// A descriptor is constant data and code of a loaded library, threads may share it
struct SharedDescriptor(&'static OsdiDescriptor);

unsafe impl Sync for SharedDescriptor {}

impl SharedDescriptor {
    fn get(&self) -> &'static OsdiDescriptor {
        self.0
    }
}

// Threads that evaluate the instances of a module at the same time, as a simulator with
// parallel device evaluation does, get one report between them.
pub fn not_scheduled_threads() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const THREADS: usize = 8;
    const EVALS: usize = 200;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    // a module reports once for as long as its library is loaded: every round needs its own
    for round in 0..8 {
        let root_file =
            tmp_dir.join(format!("openvaf_events_not_scheduled_threads_{round}_test.va"));
        std::fs::write(&root_file, NOT_SCHEDULED_SRC)?;
        let libs = compile_and_load_modules(&root_file, false);
        let desc = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "unscheduled_events");
        let desc = &SharedDescriptor(desc.unwrap());

        let ready = Barrier::new(THREADS + 1);
        let go = AtomicBool::new(false);
        record_log();
        thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    let mut device = Device::new(desc.get(), 1).unwrap();
                    // all threads evaluate for the first time together
                    ready.wait();
                    while !go.load(Ordering::Acquire) {
                        std::hint::spin_loop();
                    }
                    for _ in 0..EVALS {
                        let res = device.eval(0, EvalFlags::INITIAL_STEP, 0.25, false);
                        assert_eq!(res, 0.25);
                    }
                });
            }
            ready.wait();
            go.store(true, Ordering::Release);
        });
        let log = take_log();
        assert_eq!(log.len(), 1, "round {round}, {THREADS} threads: {log:?}");
        assert_eq!(log[0].lvl, LOG_LVL_WARN);
        assert_eq!(log[0].msg, not_scheduled_msg("unscheduled_events"));
    }
    Ok(())
}
