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
//!
//! A named event (`event a;`, `-> a;`, `@(a)`) that some statement waits for is an entry of
//! the same table. The module reports in every evaluation whether a statement raised it and
//! reads its trigger, the simulator decides when it occurs: [`named`] checks the module,
//! [`named_scheduling`] runs it on the small simulator, which applies the rule for named
//! events from the table alone. [`named_time_step`] checks the time step that the evaluation
//! behind an accept of the same time point is told.
//!
//! An event control that is never reached (`if (0) begin @(cross(...)) ...; end`) has no entry:
//! [`never_reached`] checks that the module is the one without the statement.

use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Barrier;
use std::thread;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::load::{
    osdi_str, record_log, take_log, EvalFlags, OsdiDescriptor, OsdiEvent, OsdiInstance, OsdiModel,
    EVENT_ABOVE, EVENT_ABSDELTA, EVENT_CROSS, EVENT_NAMED, EVENT_TIMER, LOG_LVL_WARN,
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

// A null argument ("two adjacent commas", Verilog-AMS 2023, Syntax 5-13) is an argument that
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

/// `raised` of a named event: every evaluation writes it, nonzero if a statement that
/// triggers the event (`-> name;`) ran in that evaluation
fn raised(instance: &OsdiInstance, event: &OsdiEvent) -> bool {
    assert_eq!((event.kind, event.num_args, event.args_given), (EVENT_NAMED, 1, 1));
    instance.read_f64(event.args_offset) != 0.0
}

/// Result of a transient run of the reference scheduler
struct Run {
    /// Times at which each event occurred
    occurred: Vec<Vec<f64>>,
    /// The changes of the input of each `transition()` that accept reported: the time at
    /// which the change begins and the new input
    posted: Vec<Vec<(f64, f64)>>,
    accepted: usize,
    rejected: usize,
    /// The largest number of evaluations that ran event statements at one time point
    max_event_evals: usize,
}

/// A minimal transient analysis that schedules `cross` events and named events using only the
/// events table.
///
/// The input is an ideal source, so a time point is solved by one evaluation. After a point
/// is solved the scheduler looks for a sign change of each event expression since the last
/// accepted point. A crossing inside a step that is not longer than the time tolerance lies
/// within the tolerance before the new point: the event occurs there. The statement runs in
/// one more evaluation with the trigger set and is committed by accept. A crossing inside a
/// longer step rejects the point: the step is repeated up to just before the crossing, which
/// is estimated by linear interpolation, and is followed by a step of the tolerance.
///
/// A named event occurs at a point at which a statement that ran there raised it. After the
/// event evaluation of a time point the scheduler reads `raised` of every named event. For
/// those that are raised and have not occurred at this point yet it evaluates once more, with
/// exactly their triggers set and every other trigger clear, and repeats this while new named
/// events are raised. Every such evaluation is accepted before the next one, which then starts
/// from what its statements assigned. In the operating point the point is solved again with
/// the triggers of the raised named events set in addition to those already set, until no new
/// one is raised.
///
/// Every accept of a point is given the time of the point and the step that led to it, and
/// the scheduler reads what accept reports after each one: the changes of the input of a
/// `transition()` that the evaluation before it posted. A later accept of the point no longer
/// reports them. The evaluation that follows an accept of the point is told the smallest
/// positive time step: no time has passed since the accepted state ([`named_time_step`]).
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
    // the named events that the last evaluation raised and that are not in `occurred`
    let newly_raised = |occurred: &[usize]| -> Vec<usize> {
        (0..events.len())
            .filter(|i| events[*i].kind == EVENT_NAMED && !occurred.contains(i))
            .filter(|i| raised(instance, &events[*i]))
            .collect()
    };
    let transitions = desc.transitions();
    // Accepts the last evaluation and reads what accept reports: `tbegin` of a `transition()`
    // is the time at which a change of its input begins, -1 if that evaluation posted none
    let accept = |run: &mut Run, t: f64, dt: f64| {
        instance.accept(model, t, dt);
        for (site, posted) in transitions.iter().zip(&mut run.posted) {
            let begin = instance.read_f64(site.tbegin_offset);
            if begin >= 0.0 {
                posted.push((begin, instance.read_f64(site.input_accepted_offset)));
            }
        }
    };
    let mut run = Run {
        occurred: vec![Vec::new(); events.len()],
        posted: vec![Vec::new(); transitions.len()],
        accepted: 0,
        rejected: 0,
        max_event_evals: 0,
    };

    // operating point: no crossing can occur, the expressions are remembered. A named event
    // that a statement raised occurs: the point is solved again with its trigger set as well.
    let mut occurred = Vec::new();
    loop {
        solve(sim, 0.0, 0.0, EvalFlags::INITIAL_STEP, &occurred);
        let raised = newly_raised(&occurred);
        if raised.is_empty() {
            break;
        }
        occurred.extend(raised);
    }
    for &i in &occurred {
        run.occurred[i].push(0.0);
    }
    accept(&mut run, 0.0, 0.0);
    // the expression of every `cross` event at the last accepted point
    let mut watches: Vec<Option<Watch>> = events
        .iter()
        .map(|event| {
            (event.kind != EVENT_NAMED).then(|| Watch { last: Cross::read(instance, event).expr })
        })
        .collect();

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
                let watch = match watch {
                    Some(watch) => watch,
                    None => continue,
                };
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
                if let Some(watch) = watch {
                    watch.last = Cross::read(instance, event).expr;
                }
            }
            if !fire.is_empty() {
                // the events occur at this point: run their statements
                solve(sim, t, step, EvalFlags::empty(), &fire);
                for &i in &fire {
                    run.occurred[i].push(t);
                }
                let mut event_evals = 1;
                // the named events that these statements raised occur at this point, and
                // those that their statements raise: each at most once, so a ring ends
                let mut occurred = Vec::new();
                loop {
                    let raised = newly_raised(&occurred);
                    if raised.is_empty() {
                        break;
                    }
                    // what the statements of the evaluation before assigned is kept
                    accept(&mut run, t, step);
                    // no time has passed since the state that was just accepted
                    solve(sim, t, f64::MIN_POSITIVE, EvalFlags::empty(), &raised);
                    for &i in &raised {
                        run.occurred[i].push(t);
                    }
                    occurred.extend(raised);
                    event_evals += 1;
                }
                run.max_event_evals = run.max_event_evals.max(event_evals);
                next_step = None;
            }
            accept(&mut run, t, step);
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

// Named events (Verilog-AMS 2023, 5.10.4). With and without `-s`: each named event that some
// statement waits for is one row of the events table (kind EVENT_NAMED, one argument), shared
// by all its `@(name)`. Argument 0 is `raised`: every evaluation writes it, nonzero if a
// `-> name` statement ran in that evaluation. Only a trigger set by the simulator runs the
// statements that wait: the module does not decide when a named event occurs.
pub fn named() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module named_events(in, out);
    inout in, out;
    electrical in, out;
    parameter real vth = 0.5;
    event hit, chain, start, idle, unheard;
    integer na, nb, nc, nd, ne, ns, ni;
    analog begin
        @(initial_step) begin
            na = 0;
            nb = 0;
            nc = 0;
            nd = 0;
            ne = 0;
            ns = 0;
            ni = 0;
            // a trigger in the statement of a global event
            -> start;
        end
        // waits; stands before the trigger in the text
        @(hit) nb = nb + 1;
        @(cross(V(in) - vth, +1)) begin
            na = na + 1;
            -> hit;
            // triggered, but nothing waits for it
            -> unheard;
        end
        @(hit) begin
            nc = nc + 1;
            // a trigger under a condition
            if (V(in) > 2.0 * vth)
                -> chain;
        end
        // a named event in a list with a monitored event
        @(chain or cross(V(in) - vth, -1)) nd = nd + 1;
        // the form without parentheses
        @hit ne = ne + 1;
        @(start) ns = ns + 1;
        // waited for, never triggered
        @(idle) ni = ni + 1;
        I(out) <+ na + 10.0 * nb + 100.0 * nc + 1e3 * nd + 1e4 * ne + 1e5 * ns + 1e6 * ni;
    end
endmodule
"#;
    // One row per named event that is waited for, where its first `@` stands, and one per
    // call of an event function. `unheard` has none.
    const HIT: usize = 0;
    const UP: usize = 1;
    const CHAIN: usize = 2;
    const DOWN: usize = 3;
    const START: usize = 4;
    const IDLE: usize = 5;
    // (kind, number of arguments, arguments given)
    let expected_events: [(u32, u32, u32); 6] = [
        (EVENT_NAMED, 1, 1),
        (EVENT_CROSS, 5, 0b00011),
        (EVENT_NAMED, 1, 1),
        (EVENT_CROSS, 5, 0b00011),
        (EVENT_NAMED, 1, 1),
        (EVENT_NAMED, 1, 1),
    ];
    let named = [HIT, CHAIN, START, IDLE];
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;

    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_named_events_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let events = desc.events();
        let table: Vec<_> = events.iter().map(|e| (e.kind, e.num_args, e.args_given)).collect();
        assert_eq!(table, expected_events, "compact={compact}");
        // no slot is shared
        let mut slots: Vec<u32> = events
            .iter()
            .flat_map(|e| (0..e.num_args).map(|arg| e.args_offset + 8 * arg))
            .chain(events.iter().map(|e| e.trigger_offset))
            .collect();
        slots.sort_unstable();
        slots.dedup();
        assert_eq!(slots.len(), 4 + 2 * 5 + 6, "compact={compact}");

        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;
        // The residual of `out` after an evaluation with the triggers of `set`, and the named
        // events that this evaluation raised
        let eval = |sim: &mut MockSimulation, flags: EvalFlags, vin: f64, set: &[usize]| {
            for i in 0..events.len() {
                instance.set_event_trigger(i, i32::from(set.contains(&i)));
            }
            sim.set_voltage("in", vin);
            sim.clear();
            let flags = flags | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS;
            instance.eval(&model, sim, flags);
            instance.load_dae(&model, sim);
            // eval reads the triggers, it never writes one
            for (i, event) in events.iter().enumerate() {
                let trigger = instance.read_i32(event.trigger_offset);
                assert_eq!(trigger, i32::from(set.contains(&i)), "compact={compact} event {i}");
            }
            let raised: Vec<usize> =
                named.iter().copied().filter(|&i| raised(&instance, &events[i])).collect();
            (sim.read_residual("out").0, raised)
        };
        // Without -s a global event is active in every evaluation, so `start` is raised in
        // every one. With -s only the initial step raises it.
        let with_start = |raised: &[usize], initial: bool| {
            let mut raised = raised.to_vec();
            if compact || initial {
                raised.push(START);
            }
            raised.sort_unstable();
            raised
        };

        // The initial step raises `start`. The statement that waits for it does not run:
        // its trigger is clear.
        let initial = eval(&mut sim, EvalFlags::INITIAL_STEP, 0.25, &[]);
        assert_eq!(initial, (0.0, with_start(&[], true)), "compact={compact} initial step");
        instance.accept(&model, 0.0, 0.0);
        sim.abstime = 1e-9;
        sim.dt = 1e-9;

        // (triggers, V(in), residual, raised). Every evaluation starts from the state after
        // the initial step: none is accepted (-s), nothing is kept (no -s).
        let evals: [(&[usize], f64, f64, &[usize]); 13] = [
            // no trigger: no statement of an event runs, nothing is raised
            (&[], 0.75, 0.0, &[]),
            // the crossing: its statement raises `hit`. The statements that wait for `hit`
            // do not run in this evaluation, so `chain` is not raised.
            (&[UP], 0.75, 1.0, &[HIT]),
            (&[UP], 1.25, 1.0, &[HIT]),
            // `hit` occurs: the three statements that wait for it run, on the one trigger
            // they share. The crossing does not occur, `hit` is not raised again. The
            // condition of the trigger of `chain` is false.
            (&[HIT], 0.75, 10110.0, &[]),
            // and true
            (&[HIT], 1.25, 10110.0, &[CHAIN]),
            // a list runs its statement if one of its events occurs, once if both do
            (&[CHAIN], 0.75, 1000.0, &[]),
            (&[DOWN], 0.75, 1000.0, &[]),
            (&[CHAIN, DOWN], 0.75, 1000.0, &[]),
            (&[START], 0.75, 1e5, &[]),
            // an event that is never triggered has a trigger like any other
            (&[IDLE], 0.75, 1e6, &[]),
            (&[UP, HIT], 1.25, 10111.0, &[HIT, CHAIN]),
            (&[HIT, UP, CHAIN, DOWN, START, IDLE], 1.25, 1111111.0, &[HIT, CHAIN]),
            // `raised` is written in every evaluation: nothing is left of the one before
            (&[], 1.25, 0.0, &[]),
        ];
        for (set, vin, residual, raised) in evals {
            let res = eval(&mut sim, EvalFlags::empty(), vin, set);
            let expected = (residual, with_start(raised, false));
            assert_eq!(res, expected, "compact={compact} triggers {set:?} V(in)={vin}");
        }
        if compact {
            continue;
        }
        // an accepted event is kept, and the next evaluation starts from it
        eval(&mut sim, EvalFlags::empty(), 1.25, &[UP]);
        instance.accept(&model, 1e-9, 1e-9);
        let res = eval(&mut sim, EvalFlags::empty(), 1.25, &[HIT]);
        assert_eq!(res, (10111.0, vec![CHAIN]), "-s, hit after the crossing");
        instance.accept(&model, 1e-9, 1e-9);
        let res = eval(&mut sim, EvalFlags::empty(), 1.25, &[CHAIN]);
        assert_eq!(res, (11111.0, vec![]), "-s, chain after hit");
    }

    // What is rejected: (declarations, statements), and the same without the error
    type Source = (&'static str, &'static str);
    let cases: [(Source, Source); 41] = [
        // a trigger outside the statement of an event control
        (("", "-> hit;"), ("", "@(cross(V(in))) -> hit;")),
        (("", "if (V(in) > 0.0) -> hit;"), ("", "@(cross(V(in))) if (V(in) > 0.0) -> hit;")),
        (("", "begin -> hit; end"), ("", "@(cross(V(in))) begin -> hit; end")),
        (("", "while (n < 0) -> hit;"), ("", "@(cross(V(in))) while (n < 0) -> hit;")),
        // the name is not a named event of the module: a variable, a net, a parameter, a
        // branch, a function, an unknown name
        (("", "@(hit) -> x;"), ("", "@(hit) -> chain;")),
        (("", "@(hit) -> in;"), ("", "@(hit) -> chain;")),
        (("", "@(hit) -> vth;"), ("", "@(hit) -> chain;")),
        (("", "@(hit) -> br;"), ("", "@(hit) -> chain;")),
        (("", "@(hit) -> twice;"), ("", "@(hit) -> chain;")),
        (("", "@(hit) -> missing;"), ("", "@(hit) -> chain;")),
        (("", "@(x) n = 1;"), ("", "@(hit) n = 1;")),
        (("", "@(in) n = 1;"), ("", "@(hit) n = 1;")),
        (("", "@(missing) n = 1;"), ("", "@(hit) n = 1;")),
        (("", "@x n = 1;"), ("", "@hit n = 1;")),
        (("", "@(hit or x) n = 1;"), ("", "@(hit or chain) n = 1;")),
        // a named event is not a value
        (("", "x = hit;"), ("", "x = n;")),
        (("", "hit = 1;"), ("", "n = 1;")),
        (("", "x = V(hit);"), ("", "x = V(in);")),
        (("", "@(cross(hit)) n = 1;"), ("", "@(cross(x)) n = 1;")),
        // nor one where a name that is no value used to get through: the discriminant of a
        // case statement, the base of a bit-select, the unknown of ddx, the coefficients of
        // a laplace filter, the port of $port_connected
        (
            ("", "case (hit) 1: x = 1.0; default: x = 2.0; endcase"),
            ("", "case (n) 1: x = 1.0; default: x = 2.0; endcase"),
        ),
        (("", "x = hit[0];"), ("real [0:1] vec;", "x = vec[0];")),
        (("", "x = ddx(x, hit);"), ("", "x = ddx(x, V(in));")),
        (
            ("", "x = laplace_nd(V(in), hit, {1.0, 1.0});"),
            ("", "x = laplace_nd(V(in), {1.0}, {1.0, 1.0});"),
        ),
        (
            ("", "x = laplace_nd(V(in), {1.0}, hit);"),
            ("", "x = laplace_nd(V(in), {1.0}, {1.0, 1.0});"),
        ),
        (("", "n = $port_connected(hit);"), ("", "n = $port_connected(in);")),
        // "Event control statements (e.g.: timer, cross) cannot be used inside conditional
        // statements unless the conditional expression is a constant expression" (5.8.4), and
        // in a loop "Event control statements are not allowed" (5.9)
        (("", "if (V(in) > 0.0) @(hit) n = 1;"), ("", "if (vth > 0.0) @(hit) n = 1;")),
        (("", "if (n > 0) @hit n = 1;"), ("", "if (vth > 0.0) @hit n = 1;")),
        (
            ("", "if (n > 0) n = 2; else @(hit) n = 1;"),
            ("", "if (vth > 0.0) n = 2; else @(hit) n = 1;"),
        ),
        (
            ("", "case (n) 1: @(hit) n = 1; default: ; endcase"),
            ("", "case (1) 1: @(hit) n = 1; default: ; endcase"),
        ),
        (("", "while (n < 0) @(hit) n = 1;"), ("", "@(hit) while (n < 0) n = 1;")),
        (
            ("", "for (n = 0; n < 2; n = n + 1) @(hit or chain) x = 1.0;"),
            ("", "@(hit or chain) for (n = 0; n < 2; n = n + 1) x = 1.0;"),
        ),
        // "An event name shall be declared explicitly before it is used" (5.10.4)
        (("", "@(late) n = 1;"), ("", "@(hit) n = 1;")),
        (("", "@late n = 1;"), ("", "@hit n = 1;")),
        (("", "@(hit) -> late;"), ("", "@(hit) -> chain;")),
        // an array of events and a hierarchical name are not supported
        (("event arr[0:3];", ""), ("event arr;", "")),
        (("", "@(hit) -> named_event_errors.chain;"), ("", "@(hit) -> chain;")),
        (("", "@(named_event_errors.hit) n = 1;"), ("", "@(hit) n = 1;")),
        // `->` is no operator of an expression
        (("", "x = n->n;"), ("", "x = n - n;")),
        // `event` is the reserved word it was: nothing else has that name
        (("real event;", ""), ("real ev;", "")),
        (("parameter real event = 1.0;", ""), ("parameter real evp = 1.0;", "")),
        (("branch (in, out) event;", ""), ("branch (in, out) evb;", "")),
    ];
    let module = |decls: &str, stmts: &str| {
        format!(
            r#"`include "disciplines.vams"
module named_event_errors(in, out);
    inout in, out;
    electrical in, out;
    branch (in, out) br;
    parameter real vth = 0.5;
    event hit, chain;
    {decls}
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
    event late;
endmodule
"#
        )
    };
    let root_file = tmp_dir.join("openvaf_named_event_errors_test.va");
    for ((decls, stmts), _) in cases {
        std::fs::write(&root_file, module(decls, stmts))?;
        assert!(!compiles(&root_file, false), "compiled: {decls} {stmts}");
    }
    // nothing but that is wrong with them
    let mut decls: Vec<&str> = cases.iter().map(|(_, (decls, _))| *decls).collect();
    decls.dedup();
    let stmts: Vec<&str> = cases.iter().map(|(_, (_, stmts))| *stmts).collect();
    std::fs::write(&root_file, module(&decls.join("\n    "), &stmts.join("\n        ")))?;
    assert!(compiles(&root_file, false), "the same declarations and statements without the error");
    assert!(compiles(&root_file, true), "the same without -s");

    // A variable that only decides whether an event is raised is kept from one evaluation
    // to the next (-s): the simulator reads `raised`
    const RAISED_STATE: &str = r#"`include "disciplines.vams"
module raised_state(in, out);
    inout in, out;
    electrical in, out;
    event third;
    integer n, m;
    analog begin
        @(initial_step) begin
            n = 0;
            m = 0;
        end
        @(cross(V(in) - 0.5, +1)) begin
            n = n + 1;
            if (n == 3)
                -> third;
        end
        @(third) m = m + 1;
        I(out) <+ m;
    end
endmodule
"#;
    let root_file = tmp_dir.join("openvaf_named_events_raised_state_test.va");
    std::fs::write(&root_file, RAISED_STATE)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    let events = desc.events();
    let kinds: Vec<u32> = events.iter().map(|event| event.kind).collect();
    assert_eq!(kinds, [EVENT_CROSS, EVENT_NAMED]);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    let instance = instance;
    sim.set_voltage("in", 0.75);
    let eval = |sim: &mut MockSimulation, flags: EvalFlags, set: &[usize]| {
        for i in 0..events.len() {
            instance.set_event_trigger(i, i32::from(set.contains(&i)));
        }
        sim.clear();
        let flags = flags | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS;
        instance.eval(&model, sim, flags);
        instance.load_dae(&model, sim);
        (sim.read_residual("out").0, raised(&instance, &events[1]))
    };
    assert_eq!(eval(&mut sim, EvalFlags::INITIAL_STEP, &[]), (0.0, false));
    instance.accept(&model, 0.0, 0.0);
    for crossing in 1..=5 {
        let res = eval(&mut sim, EvalFlags::empty(), &[0]);
        assert_eq!(res, (0.0, crossing == 3), "crossing {crossing}");
        instance.accept(&model, 1e-9 * f64::from(crossing), 1e-9);
    }
    assert_eq!(eval(&mut sim, EvalFlags::empty(), &[1]), (1.0, false));

    // A module whose only event is a named one has an events table: evaluated without
    // SCHEDULES_EVENTS it reports once that its simulator does not schedule events
    const ONLY_NAMED: &str = r#"`include "disciplines.vams"
module only_named(in, out);
    inout in, out;
    electrical in, out;
    event start;
    integer n;
    analog begin
        @(initial_step) begin
            n = 0;
            -> start;
        end
        @(start) n = n + 1;
        I(out) <+ n + V(in);
    end
endmodule
"#;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_only_named_event_{compact}_test.va"));
        std::fs::write(&root_file, ONLY_NAMED)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let kinds: Vec<u32> = libs[0].events().iter().map(|event| event.kind).collect();
        assert_eq!(kinds, [EVENT_NAMED], "compact={compact}");
        let mut device = Device::new(&libs[0], 2)?;
        record_log();
        for i in 0..2 {
            for _ in 0..10 {
                let res = device.eval(i, EvalFlags::INITIAL_STEP, 0.25, false);
                assert_eq!(res, 0.25, "compact={compact}");
            }
        }
        let log = take_log();
        assert_eq!(log.len(), 1, "compact={compact}: {log:?}");
        assert_eq!(log[0].lvl, LOG_LVL_WARN, "compact={compact}");
        assert_eq!(log[0].msg, not_scheduled_msg("only_named"), "compact={compact}");
        // a simulator that schedules events gets no report and runs the statement
        record_log();
        let flags = EvalFlags::INITIAL_STEP | EvalFlags::SCHEDULES_EVENTS;
        assert_eq!(device.eval(0, flags, 0.25, true), 1.25, "compact={compact}");
        let log = take_log();
        assert!(log.is_empty(), "compact={compact}: {log:?}");
    }

    // Every instance of a module has its own named events
    const HIERARCHY: &str = r#"`include "disciplines.vams"
module counter(in, out);
    inout in, out;
    electrical in, out;
    parameter real vth = 0.5;
    event tick;
    integer n;
    analog begin
        @(initial_step) n = 0;
        @(cross(V(in) - vth, +1)) -> tick;
        @(tick) n = n + 1;
        I(out) <+ n;
    end
endmodule

module two_counters(in, o1, o2);
    inout in, o1, o2;
    electrical in, o1, o2;
    counter #(.vth(0.25)) c1(in, o1);
    counter c2(in, o2);
endmodule
"#;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_named_events_hierarchy_{compact}_test.va"));
        std::fs::write(&root_file, HIERARCHY)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc =
            libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == "two_counters").unwrap();
        let events = desc.events();
        let kinds: Vec<u32> = events.iter().map(|event| event.kind).collect();
        assert_eq!(
            kinds,
            [EVENT_CROSS, EVENT_NAMED, EVENT_CROSS, EVENT_NAMED],
            "compact={compact}"
        );

        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;
        sim.set_voltage("in", 0.75);
        // (triggers, the counts of the two instances, raised of their events)
        let evals: [(&[usize], [f64; 2], [bool; 2]); 5] = [
            (&[], [0.0, 0.0], [false, false]),
            (&[0], [0.0, 0.0], [true, false]),
            (&[2], [0.0, 0.0], [false, true]),
            (&[1], [1.0, 0.0], [false, false]),
            (&[3], [0.0, 1.0], [false, false]),
        ];
        for (set, counts, raised_by) in evals {
            for i in 0..events.len() {
                instance.set_event_trigger(i, i32::from(set.contains(&i)));
            }
            sim.clear();
            let flags =
                EvalFlags::INITIAL_STEP | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS;
            instance.eval(&model, &mut sim, flags);
            instance.load_dae(&model, &mut sim);
            let res = ["o1", "o2"].map(|node| sim.read_residual(node).0);
            assert_eq!(res, counts, "compact={compact} triggers {set:?}");
            let res = [1, 3].map(|i| raised(&instance, &events[i]));
            assert_eq!(res, raised_by, "compact={compact} triggers {set:?}");
        }
    }
    Ok(())
}

// The rule for named events, implemented from the events table alone (see `simulate`): a
// named event occurs at a point at which a statement that ran there raised it, at most once.
// Every statement that waits for it then runs once at that point, wherever it stands in the
// text, and a statement it runs can raise another named event. A ring of events ends.
pub fn named_scheduling() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module named_scheduling(in, oa, ob, oc, od, oe, os, tb, tc, te);
    inout in, oa, ob, oc, od, oe, os, tb, tc, te;
    electrical in, oa, ob, oc, od, oe, os, tb, tc, te;
    parameter real vth = 0.6;
    parameter real ttol = 1e-12;
    event start, hit, chain;
    integer na, nb, nc, nd, ne, ns;
    real t_b, t_c, t_e;
    analog begin
        @(initial_step) begin
            na = 0;
            nb = 0;
            nc = 0;
            nd = 0;
            ne = 0;
            ns = 0;
            t_b = -1.0;
            t_c = -1.0;
            t_e = -1.0;
            // raised while the operating point is solved
            -> start;
        end
        @(start) ns = ns + 1;
        // waits; stands before the trigger in the text
        @(hit) begin nb = nb + 1; t_b = $abstime; end
        @(cross(V(in) - vth, +1, ttol)) begin na = na + 1; -> hit; end
        @(hit) begin nc = nc + 1; t_c = $abstime; -> chain; end
        @(chain or cross(V(in) - vth, -1, ttol)) nd = nd + 1;
        // the form without parentheses
        @hit begin ne = ne + 1; t_e = $abstime; end
        I(oa) <+ na;
        I(ob) <+ nb;
        I(oc) <+ nc;
        I(od) <+ nd;
        I(oe) <+ ne;
        I(os) <+ ns;
        I(tb) <+ t_b;
        I(tc) <+ t_c;
        I(te) <+ t_e;
    end
endmodule

// a ring: `a` triggers `b`, `b` triggers `a`
module named_ring(in, o0, oa, ob);
    inout in, o0, oa, ob;
    electrical in, o0, oa, ob;
    parameter real vth = 0.6;
    parameter real ttol = 1e-12;
    event a, b;
    integer n0, na, nb;
    analog begin
        @(initial_step) begin
            n0 = 0;
            na = 0;
            nb = 0;
        end
        @(a) begin na = na + 1; -> b; end
        @(cross(V(in) - vth, +1, ttol)) begin n0 = n0 + 1; -> a; end
        @(b) begin nb = nb + 1; -> a; end
        I(o0) <+ n0;
        I(oa) <+ na;
        I(ob) <+ nb;
    end
endmodule

// an event whose statement triggers it
module named_self(in, o0, oa);
    inout in, o0, oa;
    electrical in, o0, oa;
    parameter real vth = 0.6;
    parameter real ttol = 1e-12;
    event a;
    integer n0, na;
    analog begin
        @(initial_step) begin
            n0 = 0;
            na = 0;
        end
        @(cross(V(in) - vth, +1, ttol)) begin n0 = n0 + 1; -> a; end
        @(a) begin na = na + 1; -> a; end
        I(o0) <+ n0;
        I(oa) <+ na;
    end
endmodule

// a statement that raises a named event changes the input of a transition(), and so does a
// statement that waits for the event
module named_transition(in, o1, o2);
    inout in, o1, o2;
    electrical in, o1, o2;
    parameter real vth = 0.6;
    parameter real ttol = 1e-12;
    event hit;
    real lvl, cnt;
    analog begin
        @(initial_step) begin
            lvl = 0.0;
            cnt = 0.0;
        end
        @(cross(V(in) - vth, +1, ttol)) begin lvl = 1.0 - lvl; -> hit; end
        @(hit) cnt = cnt + 1.0;
        I(o1) <+ transition(lvl, 0.0, 1n);
        I(o2) <+ transition(cnt, 0.0, 1n);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_named_events_scheduling_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 4);
    let module =
        |name: &str| libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == name).unwrap();
    let kinds = |desc: &OsdiDescriptor| -> Vec<u32> {
        desc.events().iter().map(|event| event.kind).collect()
    };
    let (chained, ring, own) =
        (module("named_scheduling"), module("named_ring"), module("named_self"));
    let posting = module("named_transition");
    // rows of `named_scheduling`
    const START: usize = 0;
    const HIT: usize = 1;
    const UP: usize = 2;
    const CHAIN: usize = 3;
    const DOWN: usize = 4;
    assert_eq!(kinds(chained), [EVENT_NAMED, EVENT_NAMED, EVENT_CROSS, EVENT_NAMED, EVENT_CROSS]);
    assert_eq!(kinds(ring), [EVENT_NAMED, EVENT_CROSS, EVENT_NAMED]);
    assert_eq!(kinds(own), [EVENT_CROSS, EVENT_NAMED]);
    assert_eq!(kinds(posting), [EVENT_CROSS, EVENT_NAMED]);
    assert_eq!(posting.transitions().len(), 2);

    // 0.5 + 0.4 sin(2 pi f t) crosses 0.6 rising at (phi + k) / f and falling at (0.5 - phi + k) / f
    let phi = 0.25f64.asin() / (2.0 * PI);
    // the parameter `ttol` of a module
    let ttol = |desc: &OsdiDescriptor| {
        let params = desc.params();
        params.iter().position(|param| unsafe { osdi_str(*param.name) } == "ttol").unwrap() as u32
    };
    // (frequency of the input, time tolerance, number of periods, largest step): slow and
    // fast edges, loose and tight tolerances, two rising and two falling crossings and long
    // runs, steps far longer than the tolerance and steps that resolve a period finely
    let mut runs = Vec::new();
    for freq in [1e3, 1e6, 1e9] {
        for time_tol in [1e-3 / freq, 1e-6 / freq] {
            for (periods, steps_per_period) in [(2u32, 5.0), (2, 20.0), (2, 200.0), (25, 20.0)] {
                runs.push((freq, time_tol, periods, 1.0 / (freq * steps_per_period)));
            }
        }
    }
    runs.push((1e6, 1e-12, 300, 50e-9));
    runs.push((1e6, 1e-12, 300, 5e-9));

    for (freq, time_tol, periods, hmax) in runs {
        let what = format!("freq={freq} ttol={time_tol} periods={periods} hmax={hmax}");
        let signal = |t: f64| 0.5 + 0.4 * (2.0 * PI * freq * t).sin();
        let n = f64::from(periods);
        let tstop = n / freq;
        let rising: Vec<f64> = (0..periods).map(|k| (phi + f64::from(k)) / freq).collect();
        let falling: Vec<f64> = (0..periods).map(|k| (0.5 - phi + f64::from(k)) / freq).collect();
        let within_tol = |occurred: &[f64], crossings: &[f64], what: &str| {
            assert_eq!(occurred.len(), crossings.len(), "{what}: {occurred:?}");
            for (t_event, t_cross) in occurred.iter().zip(crossings) {
                let late = t_event - t_cross;
                assert!(
                    (0.0..=time_tol * 1.001).contains(&late),
                    "{what}: occurred {late:e} s after the crossing at {t_cross:e}"
                );
            }
        };

        let model = chained.new_model();
        model.set_real_param(ttol(chained), time_tol);
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, chained.num_terminals, 300.0)?;
        let instance = instance;
        let run = simulate(chained, &model, &instance, &mut sim, signal, tstop, hmax);
        // the tolerance of this run is the one the module gives the simulator
        let stored = instance.read_f64(chained.events()[UP].args_offset + 2 * 8);
        assert_eq!(stored, time_tol, "{what}");
        within_tol(&run.occurred[UP], &rising, &what);
        within_tol(&run.occurred[DOWN], &falling, &what);
        // a named event occurs at the time point of the statement that raised it
        assert_eq!(run.occurred[HIT], run.occurred[UP], "{what} hit");
        assert_eq!(run.occurred[CHAIN], run.occurred[UP], "{what} chain");
        assert_eq!(run.occurred[START], [0.0], "{what} start");
        // every statement ran once per point at which its event occurred: the one of the
        // list at the rising crossings (through `chain`) and at the falling ones
        let counts = ["oa", "ob", "oc", "od", "oe", "os"].map(|node| sim.read_residual(node).0);
        assert_eq!(counts, [n, n, n, 2.0 * n, n, 1.0], "{what}");
        // and saw the time of that point, before and behind the trigger in the text
        let last = *run.occurred[UP].last().unwrap();
        let times = ["tb", "tc", "te"].map(|node| sim.read_residual(node).0);
        assert_eq!(times, [last; 3], "{what}");
        // the crossing, `hit`, `chain`
        assert_eq!(run.max_event_evals, 3, "{what}");

        let model = ring.new_model();
        model.set_real_param(ttol(ring), time_tol);
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, ring.num_terminals, 300.0)?;
        let instance = instance;
        let run = simulate(ring, &model, &instance, &mut sim, signal, tstop, hmax);
        within_tol(&run.occurred[1], &rising, &what);
        assert_eq!(run.occurred[0], run.occurred[1], "{what} ring, a");
        assert_eq!(run.occurred[2], run.occurred[1], "{what} ring, b");
        // `b` raises `a` again, which has occurred at that point: the ring ends
        let counts = ["o0", "oa", "ob"].map(|node| sim.read_residual(node).0);
        assert_eq!(counts, [n, n, n], "{what} ring");
        assert_eq!(run.max_event_evals, 3, "{what} ring");

        let model = own.new_model();
        model.set_real_param(ttol(own), time_tol);
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, own.num_terminals, 300.0)?;
        let instance = instance;
        let run = simulate(own, &model, &instance, &mut sim, signal, tstop, hmax);
        within_tol(&run.occurred[0], &rising, &what);
        assert_eq!(run.occurred[1], run.occurred[0], "{what} self trigger");
        let counts = ["o0", "oa"].map(|node| sim.read_residual(node).0);
        assert_eq!(counts, [n, n], "{what} self trigger");
        assert_eq!(run.max_event_evals, 2, "{what} self trigger");

        let model = posting.new_model();
        model.set_real_param(ttol(posting), time_tol);
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, posting.num_terminals, 300.0)?;
        let instance = instance;
        let run = simulate(posting, &model, &instance, &mut sim, signal, tstop, hmax);
        within_tol(&run.occurred[0], &rising, &what);
        assert_eq!(run.occurred[1], run.occurred[0], "{what} transition, hit");
        // Each rising crossing posts one change of each input, which begins at the time
        // point of the crossing: `lvl` is changed by the statement of the crossing, in the
        // first event evaluation of the point, `cnt` by the statement that waits for `hit`,
        // in the last one
        let crossings = run.occurred[0].iter().zip(1u32..);
        let lvl: Vec<(f64, f64)> = crossings.clone().map(|(t, k)| (*t, f64::from(k % 2))).collect();
        let cnt: Vec<(f64, f64)> = crossings.map(|(t, k)| (*t, f64::from(k))).collect();
        assert_eq!(run.posted, [lvl, cnt], "{what} transition");
    }

    // The point of a crossing by hand. The accept after the first event evaluation reports
    // the change that the statement of the crossing posted. The last accept of the point no
    // longer does: the evaluation before it did not change that input. An accept that is
    // given no time step (dt = 0) reports no change at all.
    for (dt_between, first) in [(1e-9, 1e-9), (0.0, -1.0)] {
        let model = posting.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, posting.num_terminals, 300.0)?;
        let instance = instance;
        let eval = |sim: &mut MockSimulation, flags: EvalFlags, set: &[usize]| {
            for i in 0..posting.events().len() {
                instance.set_event_trigger(i, i32::from(set.contains(&i)));
            }
            sim.clear();
            let flags = flags | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS;
            instance.eval(&model, sim, flags);
        };
        // `tbegin` of the two `transition()` calls
        let begins = || -> Vec<f64> {
            let sites = posting.transitions().iter();
            sites.map(|site| instance.read_f64(site.tbegin_offset)).collect()
        };
        sim.set_voltage("in", 1.0);
        eval(&mut sim, EvalFlags::INITIAL_STEP, &[]);
        instance.accept(&model, 0.0, 0.0);
        sim.abstime = 1e-9;
        sim.dt = 1e-9;
        eval(&mut sim, EvalFlags::empty(), &[0]);
        assert!(raised(&instance, &posting.events()[1]), "dt={dt_between}");
        instance.accept(&model, 1e-9, dt_between);
        assert_eq!(begins(), [first, -1.0], "dt={dt_between}, first accept of the point");
        eval(&mut sim, EvalFlags::empty(), &[1]);
        instance.accept(&model, 1e-9, 1e-9);
        assert_eq!(begins(), [-1.0, 1e-9], "dt={dt_between}, last accept of the point");
    }
    Ok(())
}

// The evaluation that follows an accept of the same time point: no time has passed since
// the accepted state. The simulator says so with the smallest positive time step. With the
// step that led to the point a `slew()` moves a second step and `last_crossing()` puts a
// change of this instant back into the step that is over; with no time step at all the
// module takes the point for one without time.
pub fn named_time_step() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the rate is 2^20 V/s: with a step of 2^-22 s the limit of `slew()` is exactly 0.25 V
    const SRC: &str = r#"`include "disciplines.vams"
module named_time_step(in, o_slew, o_tr, o_lc);
    inout in, o_slew, o_tr, o_lc;
    electrical in, o_slew, o_tr, o_lc;
    parameter real vth = 0.6;
    parameter real ttol = 1e-12;
    event hit;
    real target, n;
    analog begin
        @(initial_step) begin
            target = 0.0;
            n = 0.0;
        end
        @(cross(V(in) - vth, +1, ttol)) begin target = 1.0; -> hit; end
        @(hit) n = n + 1.0;
        I(o_slew) <+ slew(target, 1048576.0);
        I(o_tr) <+ transition(target, 0.0, 1e-6);
        // changes its sign in the evaluation that runs the statement of `hit`
        I(o_lc) <+ last_crossing(n - 0.5, +1);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_named_events_time_step_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    const UP: usize = 0;
    const HIT: usize = 1;
    let kinds: Vec<u32> = desc.events().iter().map(|event| event.kind).collect();
    assert_eq!(kinds, [EVENT_CROSS, EVENT_NAMED]);
    let ttol = {
        let params = desc.params();
        params.iter().position(|param| unsafe { osdi_str(*param.name) } == "ttol").unwrap() as u32
    };

    // On the small simulator: `last_crossing()` reports the time point at which `hit`
    // occurred, whatever the step that led to it
    let phi = 0.25f64.asin() / (2.0 * PI);
    for freq in [1e3, 1e6, 1e9] {
        for (time_tol, steps_per_period) in
            [(1e-3 / freq, 5.0), (1e-3 / freq, 200.0), (1e-6 / freq, 5.0), (1e-6 / freq, 200.0)]
        {
            let hmax = 1.0 / (freq * steps_per_period);
            let what = format!("freq={freq} ttol={time_tol} hmax={hmax}");
            let signal = |t: f64| 0.5 + 0.4 * (2.0 * PI * freq * t).sin();
            let model = desc.new_model();
            model.set_real_param(ttol, time_tol);
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            let instance = instance;
            let run = simulate(desc, &model, &instance, &mut sim, signal, 2.0 / freq, hmax);
            assert_eq!(run.occurred[HIT], run.occurred[UP], "{what}");
            assert_eq!(run.occurred[HIT].len(), 2, "{what}");
            let late = run.occurred[HIT][0] - phi / freq;
            assert!((0.0..=time_tol * 1.001).contains(&late), "{what}: {late:e} s late");
            // the sign changed at the first `hit` only: n went from 0 to 1, then to 2
            assert_eq!(sim.read_residual("o_lc").0, run.occurred[HIT][0], "{what}");
        }
    }

    // The point of a crossing by hand, with three time steps for the evaluation behind the
    // first accept of the point: (time step, slew, transition, last_crossing)
    const STEP: f64 = 1.0 / 4194304.0; // 2^-22 s
    const WAVEFORM: f64 = 0.125; // what the simulator computed for the transition
    let cases = [
        // none has passed: the outputs are those of the accepted state, the change is now
        (f64::MIN_POSITIVE, 0.25, WAVEFORM, STEP),
        // the step once more: slew() moves a second step, the change lies half a step back
        (STEP, 0.5, WAVEFORM, 0.5 * STEP),
        // a point without time: slew() and transition() return their input, no crossing
        (0.0, 1.0, 1.0, -1.0),
    ];
    for (dt_behind, slew, transition, crossing) in cases {
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let instance = instance;
        let eval = |sim: &mut MockSimulation, flags: EvalFlags, set: &[usize]| -> [f64; 3] {
            for i in 0..desc.events().len() {
                instance.set_event_trigger(i, i32::from(set.contains(&i)));
            }
            instance.set_transition_output(0, WAVEFORM);
            sim.clear();
            let flags = flags | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS;
            instance.eval(&model, sim, flags);
            instance.load_dae(&model, sim);
            ["o_slew", "o_tr", "o_lc"].map(|node| sim.read_residual(node).0)
        };
        sim.set_voltage("in", 0.0);
        assert_eq!(eval(&mut sim, EvalFlags::INITIAL_STEP, &[]), [0.0, 0.0, -1.0]);
        instance.accept(&model, 0.0, 0.0);
        // the first event evaluation of the point: the statement of the crossing
        sim.set_voltage("in", 1.0);
        sim.abstime = STEP;
        sim.dt = STEP;
        assert_eq!(eval(&mut sim, EvalFlags::empty(), &[UP]), [0.25, WAVEFORM, -1.0]);
        assert!(raised(&instance, &desc.events()[HIT]));
        instance.accept(&model, STEP, STEP);
        // the evaluation behind that accept: the statement of `hit`
        sim.dt = dt_behind;
        assert_eq!(
            eval(&mut sim, EvalFlags::empty(), &[HIT]),
            [slew, transition, crossing],
            "dt={dt_behind:e} behind the accept"
        );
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

/// A variable that is read only by an argument of an event function or of `transition()`:
/// the threshold of a crossing, the period of a timer and a rise time, each changed by the
/// statement of the crossing.
const KEPT_ARGUMENTS_SRC: &str = r#"`include "disciplines.vams"
module kept_arguments(in, out);
    inout in, out;
    electrical in, out;
    real th, per, tr, lvl;
    analog begin
        @(initial_step) begin
            th = 0.25;
            per = 1.0;
            tr = 0.5;
        end
        @(cross(V(in) - th, +1)) begin
            th = th + 0.5;
            per = 2*per;
            tr = 2*tr;
            lvl = 1.0;
        end
        @(timer(0.0, per))
            ;
        I(out) <+ transition(lvl, 0.0, tr);
    end
endmodule
"#;

/// With hidden state (-s) such a variable is kept from one accepted point to the next like a
/// variable that reaches a contribution: the simulator reads the arguments, so the value of
/// the evaluation before is observable through them.
pub fn kept_arguments() -> Result<()> {
    let tmp_dir = Utf8PathBuf::from_path_buf(std::env::temp_dir()).unwrap();
    let root_file = tmp_dir.join("openvaf_events_kept_arguments_test.va");
    std::fs::write(&root_file, KEPT_ARGUMENTS_SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    let events = desc.events();
    let kinds: Vec<u32> = events.iter().map(|event| event.kind).collect();
    assert_eq!(kinds, [EVENT_CROSS, EVENT_TIMER]);
    let transitions = desc.transitions();
    assert_eq!(transitions.len(), 1);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    let instance = instance;
    sim.set_voltage("in", 1.0);

    // One evaluation at the next point and its accept. Returns what the simulator reads after
    // the evaluation: the expression of cross(), the period of timer(), the rise time of
    // transition(). The crossing's statement runs if `crossing` is set.
    let mut point = 0;
    let mut eval = |sim: &mut MockSimulation, flags: EvalFlags, crossing: bool| {
        instance.set_event_trigger(0, i32::from(crossing));
        instance.set_event_trigger(1, 0);
        let dt = if point == 0 { 0.0 } else { 1e-9 };
        sim.abstime = 1e-9 * f64::from(point);
        sim.dt = dt;
        sim.clear();
        instance.eval(&model, sim, flags | EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS);
        let read = (
            instance.read_f64(events[0].args_offset),
            instance.read_f64(events[1].args_offset + 8),
            instance.read_f64(transitions[0].tr_offset),
        );
        instance.accept(&model, sim.abstime, dt);
        point += 1;
        read
    };

    // the values of @(initial_step)
    assert_eq!(eval(&mut sim, EvalFlags::INITIAL_STEP, false), (0.75, 1.0, 0.5));
    // kept at a point without an event
    assert_eq!(eval(&mut sim, EvalFlags::empty(), false), (0.75, 1.0, 0.5));
    // The crossing's statement changes all three. cross() stands before it in the text and has
    // the old threshold in this evaluation, timer() and transition() stand behind it.
    assert_eq!(eval(&mut sim, EvalFlags::empty(), true), (0.75, 2.0, 1.0));
    // and the new values are kept
    assert_eq!(eval(&mut sim, EvalFlags::empty(), false), (0.25, 2.0, 1.0));
    assert_eq!(eval(&mut sim, EvalFlags::empty(), true), (0.25, 4.0, 2.0));
    assert_eq!(eval(&mut sim, EvalFlags::empty(), false), (-0.25, 4.0, 2.0));
    Ok(())
}

// A line of this module that ends with `// never` holds an event control that is never
// reached, or a trigger that is. `tock` is first waited for in such a line: its entry stands
// where the event control that can be reached waits for it.
const NEVER_REACHED_SRC: &str = r#"`include "disciplines.vams"
module unreached_events(in, clk, out);
    inout in, clk, out;
    electrical in, clk, out;
    parameter real on = 1.0;
    event tick, tock, lost;
    real a, b, c, d, e;
    analog begin
        a = 0.0;
        b = 0.0;
        c = 0.0;
        d = 0.0;
        e = 0.0;
        if (0) begin @(timer(1e-9, 2e-9)) a = 0.5; end // never
        if (0) begin @(tock) e = 0.5; end // never
        @(cross(V(clk) - 0.5, +1)) begin
            a = 1.0;
            -> tick;
        end
        if (0) begin @(cross(V(in) - 0.25, -1) or above(V(in) - 3.0)) b = 0.5; end // never
        if (1) b = 0.0; else begin @(absdelta(V(in), 0.25)) b = 0.25; end // never
        @(above(V(in) - 0.75, 1e-9)) begin
            b = 2.0;
            if (0) -> tock; // never
        end
        @(tick) c = 4.0;
        case (2) 1: begin @(lost or tick) c = 0.25; end default: c = c; endcase // never
        // reached or not by the value of a parameter: the entry stays
        if (on > 0.5) begin
            @(timer(5e-9)) begin
                d = 8.0;
                -> tock;
                -> lost;
            end
        end
        @(tock) e = 16.0;
        I(out) <+ a + b + c + d + e;
    end
endmodule
"#;

// An event control that is never reached leaves nothing: the events table, the size of the
// instance and the flags are those of the module without the lines `// never`, and for every
// set of triggers the two store the same arguments and run the same statements. The simulator
// is not told to monitor an event whose statement cannot run.
pub fn never_reached() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const CROSS: usize = 0;
    const ABOVE: usize = 1;
    const TICK: usize = 2;
    const TIMER: usize = 3;
    const TOCK: usize = 4;
    // (kind, number of arguments, arguments given)
    let expected_events: [(u32, u32, u32); 5] = [
        (EVENT_CROSS, 5, 0b00011),
        (EVENT_ABOVE, 4, 0b0011),
        (EVENT_NAMED, 1, 1),
        (EVENT_TIMER, 4, 0b0001),
        (EVENT_NAMED, 1, 1),
    ];
    let without: String = NEVER_REACHED_SRC
        .lines()
        .filter(|line| !line.ends_with("// never"))
        .flat_map(|line| [line, "\n"])
        .collect();
    assert_eq!(NEVER_REACHED_SRC.lines().count() - without.lines().count(), 6);
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let (clk, vin) = (0.75, 1.25);

    for compact in [false, true] {
        let load = |name: &str, src: &str| -> Result<&'static OsdiDescriptor> {
            let root_file =
                tmp_dir.join(format!("openvaf_never_reached_{name}_compact_{compact}_test.va"));
            std::fs::write(&root_file, src)?;
            let libs = compile_and_load_modules(&root_file, compact);
            assert_eq!(libs.len(), 1);
            Ok(&libs[0])
        };
        let descs = [load("with", NEVER_REACHED_SRC)?, load("without", &without)?];
        // the table with the place of every slot, and the storage of the module
        let facts = |desc: &OsdiDescriptor| {
            let table: Vec<_> = desc
                .events()
                .iter()
                .map(|e| (e.kind, e.num_args, e.args_given, e.args_offset, e.trigger_offset))
                .collect();
            (table, desc.instance_size, desc.model_size, desc.module_flags, desc.num_states)
        };
        assert_eq!(facts(descs[0]), facts(descs[1]), "compact={compact}");
        let table: Vec<_> =
            descs[0].events().iter().map(|e| (e.kind, e.num_args, e.args_given)).collect();
        assert_eq!(table, expected_events, "compact={compact}");

        for on in [1.0, 0.0] {
            // residual of `out`, the named events that were raised and the stored arguments
            // of the monitored events, for the triggers of `set`
            let run = |desc: &'static OsdiDescriptor, set: u32| -> Result<_> {
                let events = desc.events();
                let model = desc.new_model();
                model.set_real_param(desc.param_id("on"), on);
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                let instance = instance;
                sim.set_voltage("clk", clk);
                sim.set_voltage("in", vin);
                for i in 0..events.len() {
                    instance.set_event_trigger(i, i32::from(set & (1 << i) != 0));
                }
                sim.clear();
                let flags = EvalFlags::ANALYSIS_TRAN | EvalFlags::SCHEDULES_EVENTS;
                instance.eval(&model, &mut sim, flags);
                instance.load_dae(&model, &mut sim);
                let named: Vec<bool> =
                    [TICK, TOCK].iter().map(|&i| raised(&instance, &events[i])).collect();
                let args: Vec<f64> = [CROSS, ABOVE, TIMER]
                    .iter()
                    .flat_map(|&i| {
                        let event = &events[i];
                        (0..event.num_args)
                            .filter(move |arg| event.args_given & (1 << arg) != 0)
                            .map(|arg| instance.read_f64(event.args_offset + 8 * arg))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                // eval reads the triggers, it never writes one
                for (i, event) in events.iter().enumerate() {
                    let trigger = instance.read_i32(event.trigger_offset);
                    assert_eq!(trigger, i32::from(set & (1 << i) != 0), "event {i}");
                }
                Ok((sim.read_residual("out").0, named, args))
            };
            let reached = on > 0.5;
            for set in 0..1u32 << expected_events.len() {
                let is_set = |i: usize| set & (1 << i) != 0;
                let timer = reached && is_set(TIMER);
                let residual = f64::from(u8::from(is_set(CROSS)))
                    + 2.0 * f64::from(u8::from(is_set(ABOVE)))
                    + 4.0 * f64::from(u8::from(is_set(TICK)))
                    + 8.0 * f64::from(u8::from(timer))
                    + 16.0 * f64::from(u8::from(is_set(TOCK)));
                // an event control that does not run stores no arguments
                let start = if reached { 5e-9 } else { 0.0 };
                let expected =
                    (residual, vec![is_set(CROSS), timer], vec![0.25, 1.0, 0.5, 1e-9, start]);
                for (desc, name) in descs.iter().zip(["with", "without"]) {
                    assert_eq!(
                        run(desc, set)?,
                        expected,
                        "compact={compact} on={on} triggers {set:05b} {name}"
                    );
                }
            }
        }
    }
    Ok(())
}
