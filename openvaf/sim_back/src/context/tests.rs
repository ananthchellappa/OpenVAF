use std::fs;

use hir::diagnostics::ConsoleSink;
use hir::CompilationDB;
use hir_lower::{EventKind, PlaceKind};
use lasso::Rodeo;
use stdx::openvaf_test_data;

use crate::context::Context;
use crate::CompiledModule;

/// Expected hidden state of each module in `hidden_state.va`.
///
/// The names follow the convention of the test file: `s_*` variables are
/// hidden state, `c_*` and `n_*` variables are not, and `p_*` variables depend
/// on policy (the expected result documents the current one).
fn expected_hidden_state(module: &str) -> &'static [&'static str] {
    match module {
        "hidden_state" => &[
            "p_case_par",
            "p_fcnt",
            "p_loop_par",
            "s_acc",
            "s_ainit",
            "s_arr[0]",
            "s_arr[1]",
            "s_blkloc",
            "s_c1",
            "s_c2",
            "s_c3",
            "s_case_op",
            "s_chain_x",
            "s_chain_y",
            "s_cnt",
            "s_dep",
            "s_first",
            "s_fstep",
            "s_inner",
            "s_istep_acc",
            "s_istep_v0",
            "s_lag",
            "s_loopv",
            "s_str",
            "s_sticky",
            "s_swap1",
            "s_swap2",
            "s_trig",
        ],
        "hs_m1" | "hs_m2" | "hs_m3" | "hs_m4" | "hs_m5" | "hs_m6" => &[],
        "hs_ainit" => &["s_ainit_x"],
        // The delay, the rise time and the fall time are constants that @(initial_step)
        // assigns: such an assignment is a statement of the set-up here
        // (detect_setup_statements), and its variable no hidden state. A time that depends
        // on the solution is one: the test events_kept_arguments has it.
        "hs_tran" => &["s_tran_x"],
        _ => unreachable!("unknown module {module}"),
    }
}

/// A variable used as the seed of `$random(seed)` is hidden state, also next to an
/// unseeded `$random`. GVN used to merge different pure calls (the two random
/// callbacks), which disconnected `seed` from the output.
#[test]
fn hidden_state_random_seed() {
    let src = r#"`include "disciplines.vams"
module rnd(a, c);
    output a, c;
    electrical a, c;
    integer seed;
    analog initial begin
        seed = 12345;
    end
    analog begin
        V(a) <+ $random;
        V(c) <+ $random(seed);
    end
endmodule
"#;
    let mut db = CompilationDB::new_virtual(src).unwrap();
    db.set_full_semantics_flag(true).unwrap();
    let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    let mut literals = Rodeo::new();
    let setup_statements =
        Context::detect_setup_statements(&db, &mut literals, &modules[0], false).unwrap();
    let found: Vec<String> =
        Context::detect_hidden_state(&db, &mut literals, &modules[0], &setup_statements, false)
            .unwrap()
            .into_iter()
            .map(|var| var.name(&db).to_string())
            .collect();
    assert_eq!(found, ["seed"]);
}

/// The variables that have the value of their statement of `@(initial_step)` in every
/// evaluation, and how many such statements at the top of the analog block stay at their
/// event (`Context::detect_setup_statements`).
#[test]
fn setup_statements() {
    let cases: &[(&str, &[&str], usize)] = &[
        // from a parameter and the temperature
        ("@(initial_step) begin x = 2.0 * p; y = $temperature; end", &["x", "y"], 0),
        // system tasks do not keep the statement at its event
        ("@(initial_step) begin x = p; $strobe(\"x %g\", x); end", &["x"], 0),
        ("@(initial_step) begin $strobe(\"p %g\", p); x = p; y = 2.0 * x; end", &["x", "y"], 0),
        (
            "@(initial_step) begin if (p > 1.0) begin $strobe(\"big\"); x = 2.0; end else x = 3.0; \
             if (p < 0.0) $strobe(\"negative\"); y = x + p; end",
            &["x", "y"],
            0,
        ),
        (
            "@(initial_step) begin x = 0.0; while (x < 3.0) begin $strobe(\"x %g\", x); \
             x = x + p; end y = x; end",
            &["x", "y"],
            0,
        ),
        ("@(initial_step) begin x = p; if (x < 0.0) $fatal(0, \"x %g\", x); y = 2.0 * x; end", &["x", "y"], 0),
        // one of the two depends on the operating point: the other is known
        ("@(initial_step) begin x = 2.0 * p; y = V(a); end", &["x"], 0),
        ("@(initial_step) begin x = p; y = x + $abstime; end", &["x"], 0),
        // no variable is known: the statement stays at its event
        ("@(initial_step) x = V(a);", &[], 1),
        ("@(initial_step) x = $simparam(\"gmin\");", &[], 1),
        // a statement reads what another gave
        ("@(initial_step) x = p; @(initial_step) y = 2.0 * x;", &["x", "y"], 0),
        ("@(initial_step) x = V(a); @(initial_step) y = 2.0 * x;", &[], 2),
        // something else assigns the variable: in front, behind, another such statement
        ("x = 1.0; @(initial_step) x = 2.0 * p;", &[], 1),
        ("@(initial_step) x = 2.0 * p; x = x + 1.0;", &[], 1),
        ("@(initial_step) x = p; @(initial_step) x = 2.0 * p;", &[], 2),
        ("@(initial_step) x = p; @(initial_step) x = p;", &[], 2),
        // read from a variable that something else assigns
        ("x = 1.0; @(initial_step) x = 2.0 * p; @(initial_step) y = 2.0 * x;", &[], 2),
        // assigned under a condition: else it is what was kept
        ("@(initial_step) begin if (p > 1.0) x = 1.0; end", &[], 1),
        ("@(initial_step) begin if (p > 1.0) x = 1.0; else x = 3.0; end", &["x"], 0),
        // what must run at the event only and is no system task
        ("@(initial_step) begin x = p; $bound_step(1.0); end", &[], 1),
        // an array: its elements by constant indices, a pattern, an index of a loop
        ("@(initial_step) begin w[0] = p; w[1] = 2.0 * p; end", &["w[0]", "w[1]"], 0),
        ("@(initial_step) w = '{p, 2.0 * p};", &["w[0]", "w[1]"], 0),
        ("@(initial_step) for (i = 0; i < 2; i = i + 1) w[i] = p * i;", &["i"], 0),
        ("@(initial_step) begin w[0] = p; end w[1] = V(a);", &["w[0]"], 0),
        // not such a statement: an analysis list, an event list, under a condition
        ("@(initial_step(\"dc\")) x = p;", &[], 0),
        ("@(initial_step or cross(V(a))) x = p;", &[], 0),
        ("if (p > 0.0) begin @(initial_step) x = p; end", &[], 0),
        ("@(final_step) x = p;", &[], 0),
    ];
    for &(stmts, vars, at_event) in cases {
        let src = format!(
            r#"`include "disciplines.vams"
module m(a, c);
    inout a, c;
    electrical a, c;
    parameter real p = 2.0;
    real x, y, w[0:1];
    integer i;
    analog begin
        {stmts}
        I(a) <+ (x + w[0]) * V(a);
        I(c) <+ (y + w[1]) * V(c);
    end
endmodule
"#
        );
        let mut db = CompilationDB::new_virtual(&src).unwrap();
        db.set_full_semantics_flag(true).unwrap();
        let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
        let mut literals = Rodeo::new();
        let plan =
            Context::detect_setup_statements(&db, &mut literals, &modules[0], false).unwrap();
        let mut found: Vec<String> =
            plan.vars.iter().map(|var| var.name(&db).to_string()).collect();
        found.sort();
        assert_eq!(found, vars, "the variables of `{stmts}`");
        assert_eq!(plan.at_event.len(), at_event, "the statements at their event of `{stmts}`");
    }
}

/// An output variable (one with a `desc` or `units` attribute) that the statement of an
/// event assigns is hidden state like any other variable: the statement runs only when its
/// event occurs, so what it assigns is meant to last until the next one. `s_*` are hidden
/// state, `n_*` are not.
///
/// Every other output variable is as in `hidden_state.va` (N14 to N16): never hidden
/// state, also when it is read before it is written or written under a condition.
#[test]
fn hidden_state_event_opvar() {
    let src = r#"`include "disciplines.vams"
module ev_opvar(a, b);
    inout a, b;
    electrical a, b;
    (* desc = "sampled at a crossing, read by a contribution" *) real s_held;
    (* desc = "time of a crossing, only shown" *) real s_shown;
    (* units = "1" *) integer s_count;       // counted by a timer, only shown
    (* desc = "captured at the initial step" *) real s_istep;
    (* desc = "captured at the last point" *) real s_fstep;
    (* desc = "output argument of a function called at an event" *) real s_fun;
    (* desc = "assigned under a condition inside the statement of an event" *) real s_nested;
    (* desc = "an event of a list" *) real s_list;
    (* desc = "written in every evaluation" *) real n_always;
    (* desc = "written under a condition" *) real n_cond;
    (* desc = "read before written" *) real n_lag;
    (* desc = "assigned at an event and again in every evaluation" *) real n_over;
    real n_scratch;                          // no output variable, assigned at an event, never read
    real n_dummy;

    analog function real capture;
        input v;
        output o;
        real v, o;
        begin
            o = v;
            capture = v;
        end
    endfunction

    analog begin
        @(cross(V(a, b) - 0.5, +1))
            s_held = V(a, b);
        I(a, b) <+ 1e-15 * s_held;

        @(cross(V(a, b) - 0.3, -1)) begin
            s_shown = $abstime;
            n_scratch = V(a, b);
        end

        @(timer(0, 1e-9))
            s_count = s_count + 1;

        @(initial_step)
            s_istep = V(a, b);

        @(final_step)
            s_fstep = V(a, b);

        @(above(V(a, b) - 0.7))
            n_dummy = capture(V(a, b), s_fun);

        @(cross(V(a, b) - 0.9, 0)) begin
            if (V(a, b) > 0.0)
                s_nested = V(a, b);
        end

        @(initial_step or cross(V(a, b) - 0.2, +1))
            s_list = V(a, b);

        n_always = V(a, b);

        if (V(a, b) > 1.0)
            n_cond = V(a, b);

        I(a, b) <+ 1e-15 * n_lag;
        n_lag = V(a, b);

        @(cross(V(a, b) - 0.1, 0))
            n_over = 1.0;
        n_over = V(a, b);
    end
endmodule
"#;
    let mut db = CompilationDB::new_virtual(src).unwrap();
    db.set_full_semantics_flag(true).unwrap();
    let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    let mut literals = Rodeo::new();
    let setup_statements =
        Context::detect_setup_statements(&db, &mut literals, &modules[0], false).unwrap();
    let mut found: Vec<String> =
        Context::detect_hidden_state(&db, &mut literals, &modules[0], &setup_statements, false)
            .unwrap()
            .into_iter()
            .map(|var| var.name(&db).to_string())
            .collect();
    found.sort();
    assert_eq!(
        found,
        ["s_count", "s_fstep", "s_fun", "s_held", "s_istep", "s_list", "s_nested", "s_shown"]
    );
}

/// The offset of each `idt(expr, ic, assert)` call site is hidden state, in the
/// order of the call sites (one for each pass of a loop on a genvar), also in a
/// compact model, which has no other hidden state. The list is the text of
/// `--dump-hs`.
/// An event control that is never reached has no entry in the events table, and the
/// module stores nothing for it. The table is that of the module without the statement:
/// `second` is first waited for in such a statement, so its entry stands where the event
/// control that can be reached waits for it. `lost` is triggered and never waited for.
#[test]
fn unreached_events() {
    let src = r#"`include "disciplines.vams"
module unreached(a, b);
    inout a, b;
    electrical a, b;
    parameter real on = 1.0;
    event first, second, lost;
    real x;
    analog begin
        x = 0.0;
        if (0) begin
            @(timer(1e-9)) x = 1.0;
            @(second) x = 2.0;
        end
        @(cross(V(a, b) - 0.5, +1)) begin
            x = 3.0;
            -> first;
            -> second;
            -> lost;
        end
        if (1)
            x = x;
        else begin
            @(above(V(a, b) - 1.0) or absdelta(V(a, b), 0.1)) x = 4.0;
        end
        if (on > 0.5) begin
            @(first) x = 5.0;
        end
        case (2)
            1: begin @(lost or first) x = 6.0; end
            default: x = x;
        endcase
        @(second) x = 7.0;
        @(timer(2e-9, 1e-9)) x = 8.0;
        I(a, b) <+ x * V(a, b);
    end
endmodule
"#;
    for compact in [true, false] {
        let mut db = CompilationDB::new_virtual(src).unwrap();
        db.set_full_semantics_flag(!compact).unwrap();
        let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
        let mut literals = Rodeo::new();
        let module =
            CompiledModule::new(&db, &modules[0], &mut literals, false, false, compact, false)
                .unwrap();
        let table: Vec<String> = module
            .intern
            .events
            .iter()
            .map(|event| match event.kind {
                EventKind::Monitored(kind) => format!("{kind:?}"),
                EventKind::Named(event) => event.name(&db).to_string(),
            })
            .collect();
        assert_eq!(table, ["Cross", "first", "second", "Timer"], "compact={compact}");
        // what eval stores for the simulator: the arguments of the two event functions and
        // `raised` of the two named events
        let stored = |is_kind: &dyn Fn(&PlaceKind) -> bool| {
            module
                .intern
                .outputs
                .iter()
                .filter(|(kind, val)| is_kind(kind) && val.is_some())
                .count()
        };
        assert_eq!(stored(&|kind| matches!(kind, PlaceKind::EventArg(..))), 5 + 4);
        assert_eq!(stored(&|kind| matches!(kind, PlaceKind::EventRaised(_))), 2);
        // the flags that told which event controls are reached are no output
        let flags = module
            .intern
            .outputs
            .iter()
            .filter(|(kind, val)| format!("{kind:?}").starts_with("EventReached") && val.is_some())
            .count();
        assert_eq!(flags, 0, "compact={compact}");
    }
}

#[test]
fn hidden_state_idt_reset() {
    let every_form = fs::read_to_string(openvaf_test_data("osdi").join("idt_reset.va")).unwrap();
    // `n` is read before it is written: hidden state with full Verilog-A semantics
    let beside_a_variable = r#"`include "disciplines.vams"
module idt_reset_count(in, rst, out);
    inout in, rst, out;
    electrical in, rst, out;
    integer n;
    analog begin
        if (V(rst) > 0.5)
            n = n + 1;
        I(out) <+ idt(V(in), n, V(rst) > 0.5);
    end
endmodule
"#;
    let dump = |src: &str, compact: bool| {
        let mut db = CompilationDB::new_virtual(src).unwrap();
        db.set_full_semantics_flag(!compact).unwrap();
        let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
        let mut literals = Rodeo::new();
        let compiled =
            CompiledModule::new(&db, &modules[0], &mut literals, false, false, compact, false)
                .unwrap();
        assert_eq!(compiled.compact, compact);
        crate::hidden_state_dump(&db, &modules[0], &compiled.hidden_state)
    };

    let seven_offsets = "Hidden state of idt_reset
  idt offset #0
  idt offset #1
  idt offset #2
  idt offset #3
  idt offset #4
  idt offset #5
  idt offset #6
";
    assert_eq!(dump(&every_form, true), seven_offsets);
    assert_eq!(dump(&every_form, false), seven_offsets);
    assert_eq!(dump(beside_a_variable, true), "Hidden state of idt_reset_count\n  idt offset #0\n");
    assert_eq!(
        dump(beside_a_variable, false),
        "Hidden state of idt_reset_count\n  n\n  idt offset #0\n"
    );
}

#[test]
fn hidden_state() {
    let src =
        fs::read_to_string(openvaf_test_data("hidden_state").join("hidden_state.va")).unwrap();
    let db = CompilationDB::new_virtual(&src).unwrap();
    let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    assert_eq!(modules.len(), 9);
    let mut literals = Rodeo::new();
    for module in &modules {
        let name = module.module.name(&db);
        let setup_statements =
            Context::detect_setup_statements(&db, &mut literals, module, false).unwrap();
        let mut found: Vec<String> =
            Context::detect_hidden_state(&db, &mut literals, module, &setup_statements, false)
                .unwrap()
                .into_iter()
                .map(|var| var.name(&db).to_string())
                .collect();
        found.sort();
        for var in &found {
            assert!(
                var.starts_with("s_") || var.starts_with("p_"),
                "{var} in module {name} is not hidden state"
            );
        }
        let mut expected = expected_hidden_state(&name).to_vec();
        expected.sort();
        assert_eq!(found, expected, "hidden state of module {name}");
    }
}

/// The numbers of values, instructions and blocks of the unoptimized MIR of a module
/// with arrays of `len` elements that are read and written with an index that is known
/// only when the module runs.
fn runtime_index_mir_size(len: usize) -> [usize; 3] {
    let last = len - 1;
    let src = format!(
        r#"`include "disciplines.vams"
module big(a, b);
    inout a, b;
    electrical a, b;
    parameter real p[0:{last}] = '{{{len}{{1.0}}}};
    real x[0:{last}];
    real y[0:{last}];
    integer i;
    real s;
    analog begin
        for (i = 0; i < {len}; i = i + 1)
            x[i] = i + p[i];
        for (i = 0; i < {len}; i = i + 1)
            y[i] = 2*x[i];
        s = 0;
        for (i = 0; i < {len}; i = i + 1)
            s = s + x[i] + y[{last} - i];
        I(a, b) <+ 1u*s*V(a, b);
    end
endmodule
"#
    );
    let db = CompilationDB::new_virtual(&src).unwrap();
    let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    let mut literals = Rodeo::new();
    let context = Context::new(&db, &mut literals, &modules[0], &[], false).unwrap();
    let func = &context.func;
    [func.dfg.num_values(), func.dfg.num_insts(), func.layout.num_blocks()]
}

/// The MIR of a module that reads and assigns its arrays with a run-time index grows
/// with the number of their elements, not with the square of it: with four times the
/// elements it has about four times the values, instructions and blocks.
///
/// It was the square. To find the value of a variable at the end of the search for
/// the element that an index selects, the SSA construction went through every block
/// of that search, for every element of every array, and made a value in each. An
/// array of 5000 elements that is read in a loop asked for more than 6 GB.
#[test]
fn array_runtime_index_is_linear() {
    let small = runtime_index_mir_size(64);
    let large = runtime_index_mir_size(256);
    for (what, small, large) in [
        ("values", small[0], large[0]),
        ("instructions", small[1], large[1]),
        ("blocks", small[2], large[2]),
    ] {
        assert!(large <= 5 * small, "{what}: {small} with 64 elements, {large} with 256 elements");
    }
}

/// A source location is recorded for the instruction that was made at it. One that the
/// SSA construction inserts where two values of a variable meet has none: no expression
/// of the module made it.
///
/// The code generation reads the sign of the location: a derivative has the negative of
/// the location of the instruction that it is the derivative of, and is compiled with
/// fast-math flags. The locations were shifted by one instruction for every phi that had
/// been inserted, so a phi had the location of the instruction behind it and the last
/// instructions of a module had none.
#[test]
fn source_locations_stay_with_their_instructions() {
    let src = r#"`include "disciplines.vams"
module locations(a, b);
    inout a, b;
    electrical a, b;
    parameter real p = 1.0;
    real x, y;
    integer i;
    analog begin
        if (V(a, b) > 0.0)
            x = p;
        else
            x = 2.0 * p;
        y = 0.0;
        for (i = 0; i < 3; i = i + 1)
            y = y + x;
        I(a, b) <+ exp(y * V(a, b));
    end
endmodule
"#;
    let db = CompilationDB::new_virtual(src).unwrap();
    let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    let mut literals = Rodeo::new();
    let context = Context::new(&db, &mut literals, &modules[0], &[], false).unwrap();
    let func = &context.func;

    let mut phis = 0;
    let mut exps = 0;
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            let loc = func.srclocs.get(inst).copied().unwrap_or_default();
            match func.dfg.insts[inst] {
                mir::InstructionData::PhiNode(_) => {
                    phis += 1;
                    assert!(loc.is_default(), "a phi with the source location {loc}");
                }
                mir::InstructionData::Unary { opcode: mir::Opcode::Exp, .. } => {
                    exps += 1;
                    assert!(!loc.is_default(), "exp without a source location");
                }
                _ => (),
            }
        }
    }
    // x behind the condition, and i and y in the loop
    assert!(phis >= 3, "{phis} phis");
    assert_eq!(exps, 1);
}

/// The numbers of values, instructions and blocks of the unoptimized MIR of a module with
/// `vars` variables that are assigned once and read at the end, and `ifs` conditional
/// statements between that assign none of them.
fn conditions_mir_size(vars: usize, ifs: usize) -> [usize; 3] {
    use std::fmt::Write;
    let mut decls = String::new();
    let mut assigns = String::new();
    let mut sum = String::from("0.0");
    for k in 0..vars {
        write!(decls, "    real x{k};\n").unwrap();
        write!(assigns, "        x{k} = {k} * p;\n").unwrap();
        write!(sum, " + x{k}").unwrap();
    }
    let mut conditions = String::new();
    for k in 0..ifs {
        // one with both branches, one with one, and one in another
        write!(
            conditions,
            "        if (p > {k}) t = t + 1.0; else t = t - 1.0;\n        if (p > {k}.5) begin \
             if (q > {k}) t = 2.0 * t; end\n"
        )
        .unwrap();
    }
    let src = format!(
        r#"`include "disciplines.vams"
module conditions(a, b);
    inout a, b;
    electrical a, b;
    parameter real p = 1.0;
    parameter real q = 1.0;
    real t;
{decls}
    analog begin
        t = 0.0;
{assigns}
{conditions}
        I(a, b) <+ 1u * (t + {sum}) * V(a, b);
    end
endmodule
"#
    );
    let db = CompilationDB::new_virtual(&src).unwrap();
    let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    let mut literals = Rodeo::new();
    let context = Context::new(&db, &mut literals, &modules[0], &[], true).unwrap();
    let func = &context.func;
    [func.dfg.num_values(), func.dfg.num_insts(), func.layout.num_blocks()]
}

/// The MIR of a module grows with the number of its variables and with the number of its
/// conditional statements, not with the product of the two.
///
/// It was the product. To find the value of a variable behind a conditional statement, the
/// SSA construction made a value where the two branches meet and looked the variable up in
/// both, also for a variable that neither branch assigns: one value for each variable
/// that is read behind each conditional statement that stands between its assignment and
/// the place where it is read. The analog block of BSIM4 has several thousand conditional
/// statements and more than two thousand variables: 10 million values for 27 thousand
/// instructions without `-s`, and 19 million where the hidden state is found.
///
/// A variable that no branch assigns is looked up in front of the conditional statement
/// (`FunctionBuilder::declare_bypass_except`).
#[test]
fn conditions_are_linear() {
    let small = conditions_mir_size(50, 50);
    let more_vars = conditions_mir_size(200, 50);
    let more_ifs = conditions_mir_size(50, 200);
    let both = conditions_mir_size(200, 200);
    eprintln!("values, instructions, blocks: {small:?} {more_vars:?} {more_ifs:?} {both:?}");
    for (what, k) in [("values", 0), ("instructions", 1), ("blocks", 2)] {
        let (small, more_vars, more_ifs, both) = (small[k], more_vars[k], more_ifs[k], both[k]);
        assert!(
            both <= more_vars + more_ifs,
            "{what}: {small} with 50 variables and 50 conditions, {more_vars} with 200 \
             variables, {more_ifs} with 200 conditions, {both} with both"
        );
    }
}
