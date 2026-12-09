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
//! crossing.

use std::f64::consts::PI;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    EvalFlags, OsdiDescriptor, OsdiEvent, OsdiInstance, OsdiModel, EVENT_ABOVE, EVENT_ABSDELTA,
    EVENT_CROSS, EVENT_TIMER,
};
use crate::mock_sim::MockSimulation;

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
            instance.eval(&model, sim, flags | EvalFlags::ANALYSIS_TRAN);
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
        instance.eval(model, sim, flags | EvalFlags::ANALYSIS_TRAN);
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
