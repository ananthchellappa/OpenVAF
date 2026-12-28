use std::fs;

use expect_test::expect_file;
use hir::diagnostics::ConsoleSink;
use hir::CompilationDB;
use hir_lower::PlaceKind;
use indoc::indoc;
use lasso::Rodeo;
use stdx::{integration_test_dir, openvaf_test_data};

use crate::context::{Context, OptimiziationStage};
use crate::dae::DaeSystem;
use crate::init::Initialization;
use crate::topology::Topology;

fn run_test(src: &str) {
    let db = CompilationDB::new_virtual(src).unwrap();
    let module = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap().remove(0);
    let mut literals = Rodeo::new();
    let mut cx = Context::new(&db, &mut literals, &module, &[], true).unwrap();
    let init = build_init(&mut cx);
    let name = module.module.name(&db);
    let test_dir = openvaf_test_data("init");
    let topology = format!("{:#?}\n{:#?}", init.cached_vals, init.cache_slots);
    expect_file![test_dir.join(format!("{name}_system.snap"))].assert_eq(&topology);
    let func = format!("{:#?}", init.func);
    expect_file![test_dir.join(format!("{name}_init_mir.snap"))].assert_eq(&func);
    let func = format!("{:#?}", &cx.func);
    expect_file![test_dir.join(format!("{name}_eval_mir.snap"))].assert_eq(&func);
}

fn build_init(cx: &mut Context) -> Initialization {
    cx.compute_outputs(true);
    cx.compute_cfg();
    cx.optimize(OptimiziationStage::Initial);

    let topology = Topology::new(cx);
    let mut dae_system = DaeSystem::new(cx, topology);

    cx.compute_cfg();
    let gvn = cx.optimize(OptimiziationStage::PostDerivative);
    dae_system.sparsify(cx);

    cx.refresh_op_dependent_insts();
    let init = Initialization::new(cx, gvn).unwrap();
    assert!(cx.func.validate());
    assert!(init.func.validate());
    init
}

#[test]
fn diode() {
    let src = fs::read_to_string(integration_test_dir("DIODE").join("diode.va")).unwrap();
    run_test(&src);
}

#[test]
fn resistor() {
    cov_mark::check!(cache_output);
    cov_mark::check!(op_independent_output);
    let src = fs::read_to_string(integration_test_dir("RESISTOR").join("resistor.va")).unwrap();
    run_test(&src);
}

#[test]
fn op_dependent_collapse_hint() {
    cov_mark::check!(ignore_if_op_dependent);
    let src = indoc! {r#"
        `include "disciplines.vams"
        module op_dependent_collapse_hint(inout a, inout c);
            electrical a, c, d;
            parameter real foo=1.0;
            analog begin
                if (foo == 0) 
                    V(d) <+ 0.0;
                if (V(a, c) < 0) 
                    V(d) <+ 0.0;
                else
                    V(d) <+ foo;
                I(a, c) <+ V(d);
            end
        endmodule
    "#};
    run_test(src);
}

#[test]
fn analysis() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module analysis_dependent(inout a, inout c);
            electrical a, c;
            parameter real R=1.0;
            analog begin
                if (analysis("tran"))
                    I(a, c) <+ R * V(a,c);
            end
        endmodule
    "#};
    run_test(src);
}

/// The values of the hidden state variables after the analog initial blocks are
/// computed by init. The MIR of the modules with hidden state is compared to
/// snapshots.
#[test]
fn hidden_state() {
    let src =
        fs::read_to_string(openvaf_test_data("hidden_state").join("hidden_state.va")).unwrap();
    let db = CompilationDB::new_virtual(&src).unwrap();
    let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    let test_dir = openvaf_test_data("init").join("hidden_state");
    let mut literals = Rodeo::new();
    for module in &modules {
        let name = module.module.name(&db);
        let setup_statements =
            Context::detect_setup_statements(&db, &mut literals, module, false).unwrap();
        let hidden_state =
            Context::detect_hidden_state(&db, &mut literals, module, &setup_statements, false)
                .unwrap();
        let mut cx = Context::with_setup_statements(
            &db,
            &mut literals,
            module,
            &hidden_state,
            false,
            Some(&setup_statements),
            false,
        )
        .unwrap();
        let init = build_init(&mut cx);

        let mut outputs = String::new();
        for var in &hidden_state {
            let kind = PlaceKind::HiddenStateInit(*var);
            let val = init.intern.outputs.get(&kind).and_then(|val| val.expand());
            let val =
                val.unwrap_or_else(|| panic!("no init value for {} in {name}", var.name(&db)));
            assert!(
                cx.intern.outputs[&kind].is_none(),
                "init value of {} in {name} is an eval output",
                var.name(&db)
            );
            outputs.push_str(&format!("{} -> {val}\n", var.name(&db)));
        }

        if !matches!(&*name, "hidden_state" | "hs_ainit") {
            continue;
        }
        expect_file![test_dir.join(format!("{name}_outputs.snap"))].assert_eq(&outputs);
        let func = format!("{:#?}", init.func);
        expect_file![test_dir.join(format!("{name}_init_mir.snap"))].assert_eq(&func);
        let func = format!("{:#?}", &cx.func);
        expect_file![test_dir.join(format!("{name}_eval_mir.snap"))].assert_eq(&func);
    }
}

/// How often the set-up of the instance and the evaluation call the callback of `$swrite`
/// and `$sformat` in a module with the string variable `o`, declared with `decl`, whose
/// analog block has the statement `stmt`
fn text_calls(decl: &str, stmt: &str) -> (usize, usize) {
    let src = format!(
        "`include \"disciplines.vams\"\nmodule text_calls(inout a, inout c);\n    electrical a, \
         c;\n    parameter integer k = 5;\n    {decl} string o;\n    analog begin\n        \
         {stmt}\n        I(a, c) <+ V(a, c);\n    end\nendmodule\n"
    );
    let db = CompilationDB::new_virtual(&src).unwrap();
    let module = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap().remove(0);
    let mut literals = Rodeo::new();
    let mut cx = Context::new(&db, &mut literals, &module, &[], true).unwrap();
    let init = build_init(&mut cx);
    let count = |dump: String| {
        let ids: Vec<&str> = dump
            .lines()
            // a function without a side effect is declared as `const fn`
            .filter(|line| line.contains(" fn %swrite("))
            .filter_map(|line| line.trim().split(' ').next())
            .collect();
        dump.lines()
            .filter(|line| ids.iter().any(|id| line.contains(&format!("call {id}("))))
            .count()
    };
    (count(format!("{:#?}", init.func)), count(format!("{:#?}", &cx.func)))
}

const OUTPUT: &str = "(* desc = \"t\" *)";

/// The text of `$swrite` and of `$sformat` is a value. One that follows from the parameters
/// is made once, at the set-up of the instance, also with `%m` in it, and the evaluation
/// makes none.
#[test]
fn text_of_parameters() {
    assert_eq!(text_calls(OUTPUT, "$swrite(o, \"k=%d\", k);"), (1, 0));
    assert_eq!(text_calls(OUTPUT, "$sformat(o, \"%m k=%d\", k);"), (1, 0));
}

/// A text that reads a potential is made in the evaluation and not at the set-up
#[test]
fn text_of_a_potential() {
    assert_eq!(text_calls(OUTPUT, "$swrite(o, \"v=%g\", V(a, c));"), (0, 1));
    assert_eq!(text_calls(OUTPUT, "$sformat(o, \"%m v=%g k=%d\", V(a, c), k);"), (0, 1));
}

/// A text that nothing reads is not made
#[test]
fn text_unread() {
    assert_eq!(text_calls("", "$swrite(o, \"v=%g\", V(a, c));"), (0, 0));
    assert_eq!(text_calls("", "$sformat(o, \"k=%d\", k);"), (0, 0));
}

/// How often the set-up of the instance and the evaluation call a function that scans for
/// `$sscanf` (the value of the call, a number, a text) in a module with the items `items`
/// and the analog block `stmts`, compiled with full Verilog-A semantics (`-s`) unless
/// `compact`
fn scan_calls(items: &str, stmts: &str, compact: bool) -> (usize, usize) {
    let items = format!(
        "    parameter string ps = \"12 abc\";\n{items}    analog begin\n{stmts}        I(a, c) <+ \
         V(a, c);\n    end\n"
    );
    calls_of(&items, compact, "%sscanf").unwrap()
}

const SCANNED: &str = "    (* desc = \"t\" *) integer code;\n    (* desc = \"t\" *) integer i;\n";

/// `$sscanf` is a value. A scan of a parameter or of a literal is made once, at the set-up
/// of the instance, and the evaluation makes none: the value of the call and the number of
/// the destination, which an assignment precedes. So with `-s` and without.
#[test]
fn scan_of_parameters() {
    let stmts = "        i = 0;\n        code = $sscanf(ps, \"%d\", i);\n";
    assert_eq!(scan_calls(SCANNED, stmts, true), (2, 0));
    assert_eq!(scan_calls(SCANNED, stmts, false), (2, 0));
    let stmts = "        i = 0;\n        code = $sscanf(\"12 abc\", \"%d\", i);\n";
    assert_eq!(scan_calls(SCANNED, stmts, true), (2, 0));
    assert_eq!(scan_calls(SCANNED, stmts, false), (2, 0));
}

/// A scan that reads a potential is made in the evaluation and not at the set-up
#[test]
fn scan_of_a_potential() {
    let stmts = "        i = 0;\n        code = $sscanf(V(a, c) > 0.5 ? ps : \"7\", \"%d\", i);\n";
    assert_eq!(scan_calls(SCANNED, stmts, true), (0, 2));
    assert_eq!(scan_calls(SCANNED, stmts, false), (0, 2));
}

/// A destination that is read before it is assigned is hidden state with `-s`: what it has
/// behind the call depends on what it had, so the number is read in the evaluation, while
/// the value of the call is still made at the set-up. Without `-s` the destination has its
/// first value in front of the call, and all is made at the set-up.
#[test]
fn scan_into_hidden_state() {
    let items =
        "    (* desc = \"t\" *) integer code;\n    (* desc = \"t\" *) integer o;\n    integer i;\n";
    let stmts = "        code = $sscanf(ps, \"%d\", i);\n        o = i;\n";
    assert_eq!(scan_calls(items, stmts, false), (1, 1));
    assert_eq!(scan_calls(items, stmts, true), (2, 0));
}

/// A scan whose destinations and whose value nothing reads is not made
#[test]
fn scan_unread() {
    let items = "    integer code, i;\n    string t;\n";
    let stmts = "        code = $sscanf(ps, \"%d %s\", i, t);\n        $sscanf(V(a, c) > 0.5 ? ps : \"7\", \"%d\", i);\n";
    assert_eq!(scan_calls(items, stmts, true), (0, 0));
    assert_eq!(scan_calls(items, stmts, false), (0, 0));
}

/// How often the set-up of the instance and the evaluation ask the simulator for a
/// parameter (`$simparam`, `$simparam$str`) in a module with the items `items`, compiled
/// with full Verilog-A semantics (`-s`) unless `compact`
fn simparam_calls(items: &str, compact: bool) -> (usize, usize) {
    calls_of(items, compact, "simparam").unwrap()
}

/// The same for the calls that the set-up of the instance is to make alone (the callbacks
/// `setup_simparam`, `setup_simparam_opt` and `setup_simparam_str`), with `-s`
fn setup_simparam_calls(items: &str) -> (usize, usize) {
    calls_of(items, false, "%setup_simparam").unwrap()
}

/// How often the set-up of the instance and the evaluation call a callback with `part` in
/// its declaration, in a module with the items `items`; `Err`: the kept variable whose
/// initial value the set-up cannot know, for which the module is not compiled
fn calls_of(items: &str, compact: bool, part: &str) -> Result<(usize, usize), String> {
    let src = format!(
        "`include \"disciplines.vams\"\nmodule simparam_calls(inout a, inout c);\n    electrical \
         a, c;\n{items}endmodule\n"
    );
    let mut db = CompilationDB::new_virtual(&src).unwrap();
    db.set_full_semantics_flag(!compact).unwrap();
    let modules = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    let mut literals = Rodeo::new();
    let module = match crate::CompiledModule::new(
        &db,
        &modules[0],
        &mut literals,
        false,
        false,
        compact,
        false,
    ) {
        Ok(module) => module,
        Err(crate::NotCompiled::NoInitialValue(PlaceKind::HiddenStateInit(var))) => {
            return Err(var.name(&db).to_string())
        }
        Err(err) => panic!("{err:?}"),
    };
    let count = |dump: String| {
        let ids: Vec<&str> = dump
            .lines()
            .filter(|line| line.contains(" fn %") && line.contains(part))
            .filter_map(|line| line.trim().split(' ').next())
            .collect();
        dump.lines()
            .filter(|line| ids.iter().any(|id| line.contains(&format!("call {id}("))))
            .count()
    };
    Ok((count(format!("{:#?}", module.init.func)), count(format!("{:#?}", &module.eval))))
}

/// `x` behind the analog initial block or the first value: kept, because an event assigns
/// it, and not kept
const KEPT: &str =
    "    analog begin\n        @(cross(V(a) - 10.0, 0)) x = 5.0;\n        I(a, c) <+ \
                    x * V(a, c);\n    end\n";
const NOT_KEPT: &str = "    analog I(a, c) <+ x * V(a, c);\n";
/// The same with a call of the analog block that has the arguments of the other call
const KEPT_TWICE: &str =
    "    analog begin\n        @(cross(V(a) - 10.0, 0)) x = 5.0;\n        I(a, \
                          c) <+ (x + $simparam(\"known\", 2.0)) * V(a, c);\n    end\n";
const NOT_KEPT_TWICE: &str = "    analog I(a, c) <+ (x + $simparam(\"known\", 2.0)) * V(a, c);\n";

/// With full Verilog-A semantics the analog initial block runs once, at the set-up of the
/// instance: a call of `$simparam` or `$simparam$str` in it is made there and not in the
/// evaluation, for a variable that is kept and for one that is not, wherever it stands.
/// Without `-s` the block is a part of every evaluation.
#[test]
fn simparam_of_initial_block() {
    let block = |stmt: &str, rest: &str| {
        format!(
            "    real x;\n    string s;\n    analog initial begin\n        {stmt}\n    end\n{rest}"
        )
    };
    let stmts = [
        ("x = $simparam(\"known\", 2.0);", 1),
        ("x = $simparam(\"known\");", 1),
        ("s = $simparam$str(\"cwd\"); x = (s == \"/w\") ? 3.0 : 5.0;", 1),
        ("if ($simparam(\"known\", 2.0) > 2.5) x = 3.0; else x = 4.0;", 1),
        ("$swrite(s, \"%g\", $simparam(\"known\", 2.0)); x = (s == \"3\") ? 3.0 : 5.0;", 1),
        // a default that is no number: the call with 0 and with 1 as its default
        ("x = $simparam(\"known\", 2.0 * $temperature);", 2),
        ("x = 2.0; $display(\"g=%g\", $simparam(\"known\", 2.0));", 1),
    ];
    for (stmt, calls) in stmts {
        for rest in [KEPT, NOT_KEPT] {
            assert_eq!(simparam_calls(&block(stmt, rest), false), (calls, 0), "-s: {stmt}{rest}");
            assert_eq!(simparam_calls(&block(stmt, rest), true), (0, calls), "{stmt}{rest}");
        }
    }
}

/// The first value of a variable is read at the set-up of the instance, with `-s` and
/// without, also where the variable is kept
#[test]
fn simparam_of_first_value() {
    for decl in ["real x = $simparam(\"known\", 2.0);", "real x = 2.0 * $simparam(\"known\");"] {
        let kept = format!("    {decl}\n{KEPT}");
        let not_kept = format!("    {decl}\n{NOT_KEPT}");
        assert_eq!(simparam_calls(&kept, false), (1, 0), "-s: {decl} kept");
        assert_eq!(simparam_calls(&not_kept, false), (1, 0), "-s: {decl}");
        assert_eq!(simparam_calls(&not_kept, true), (1, 0), "{decl}");
    }
}

/// A call of the set-up and a call of the analog block with the same arguments are two
/// calls: the set-up makes the one and the evaluation the other
#[test]
fn simparam_of_setup_is_not_that_of_the_evaluation() {
    let block = "    real x;\n    analog initial x = $simparam(\"known\", 2.0);\n";
    let first = "    real x = $simparam(\"known\", 2.0);\n";
    assert_eq!(simparam_calls(&format!("{block}{KEPT_TWICE}"), false), (1, 1), "-s: block, kept");
    assert_eq!(simparam_calls(&format!("{block}{NOT_KEPT_TWICE}"), false), (1, 1), "-s: block");
    assert_eq!(simparam_calls(&format!("{first}{KEPT_TWICE}"), false), (1, 1), "-s: first, kept");
    assert_eq!(simparam_calls(&format!("{first}{NOT_KEPT_TWICE}"), false), (1, 1), "-s: first");
    assert_eq!(simparam_calls(&format!("{first}{NOT_KEPT_TWICE}"), true), (1, 1), "first");
    // without `-s` the block and the analog block are one evaluation, with one call
    assert_eq!(simparam_calls(&format!("{block}{NOT_KEPT_TWICE}"), true), (0, 1), "block");
}

/// What the set-up asks the simulator is no call of the evaluation, also where a statement
/// that stays in the evaluation reads it. `$table_model` in the analog initial block stores
/// its samples and its input for the instance in the set-up and again in each evaluation
/// (calls with a side effect, as for an input that is a parameter): the evaluation has the
/// input and the samples that the set-up was given, and does not ask for them again.
#[test]
fn simparam_of_setup_is_no_call_of_the_evaluation() {
    let table = |input: &str, high: &str, rest: &str| {
        format!(
            "    real x;\n    analog initial x = $table_model({input}, '{{0.0, {high}}}, '{{0.0, \
             20.0}}, \"1L\");\n{rest}"
        )
    };
    let known = "$simparam(\"known\", 2.0)";
    for rest in [KEPT, NOT_KEPT] {
        // the input, with a default and without
        assert_eq!(setup_simparam_calls(&table(known, "10.0", rest)), (1, 0), "{rest}");
        assert_eq!(
            setup_simparam_calls(&table("$simparam(\"onlysi\")", "10.0", rest)),
            (1, 0),
            "{rest}"
        );
        // a sample
        assert_eq!(setup_simparam_calls(&table("1.0", known, rest)), (1, 0), "{rest}");
        // a look-up of the analog block with the same input: its call is the evaluation's
        let lookup = format!("$table_model({known}, '{{0.0, 10.0}}, '{{0.0, 20.0}}, \"1L\")");
        let twin = rest.replace("x * V(a, c)", &format!("(x + {lookup}) * V(a, c)"));
        assert_ne!(twin, rest);
        assert_eq!(setup_simparam_calls(&table(known, "10.0", &twin)), (1, 0), "{twin}");
        assert_eq!(simparam_calls(&table(known, "10.0", &twin), false), (1, 1), "{twin}");
    }
}

/// `analysis()` and `$abstime` in an analog function pass the validation where the analog
/// initial block calls the function, and `$abstime` also where a first value calls it. A
/// function that reads the analysis:
const BY_ANALYSIS: &str =
    "    analog function real fa;\n        input v;\n        real v;\n        \
                           fa = analysis(\"dc\") ? v : 2.0 * v;\n    endfunction\n";
/// and one that reads the time
const BY_TIME: &str =
    "    analog function real ft;\n        input v;\n        real v;\n        ft = \
                       v + $abstime;\n    endfunction\n";

/// The initial value of a kept variable that the set-up of the instance cannot know: the
/// time as its first value, `analysis()` or `$abstime` in an analog function that the
/// analog initial block calls, and `$abstime` in one that the first value calls (with
/// `analysis()` there the validation refuses the first value). With `-s` the module is not
/// compiled, and the variable is named; without `-s`, and where nothing keeps the
/// variable, it is.
#[test]
fn initial_value_not_known() {
    let sources = [
        "    real x = $abstime;\n".to_owned(),
        format!("{BY_ANALYSIS}    real x;\n    analog initial x = fa(1.0);\n"),
        format!("{BY_TIME}    real x;\n    analog initial x = ft(1.0);\n"),
        format!("{BY_TIME}    real x = ft(1.0);\n"),
    ];
    for items in sources {
        let kept = format!("{items}{KEPT}");
        assert_eq!(calls_of(&kept, false, "simparam"), Err("x".to_owned()), "-s: {items}");
        assert_eq!(calls_of(&kept, true, "simparam"), Ok((0, 0)), "{items}");
        let not_kept = format!("{items}{NOT_KEPT}");
        assert_eq!(calls_of(&not_kept, false, "simparam"), Ok((0, 0)), "-s: {items}, not kept");
    }
}

/// A call of the block that the set-up cannot make, in an analog function that the block
/// calls: under `analysis()`, or with a name that `analysis()` chooses. It depends on the
/// operating point as the analysis does, and stays a call of the evaluation where nothing
/// keeps the variable; a kept variable has no initial value then. With a default that
/// reads the time the two calls of the default (with 0 and with 1) are the set-up's, and
/// the evaluation has their answers; so it has the text of the set-up that it compares
/// with a text of the analysis.
#[test]
fn simparam_of_setup_that_depends_on_the_analysis() {
    let block = |body: &str| {
        format!(
            "    analog function real fa;\n        input v;\n        real v;\n        fa = \
             {body};\n    endfunction\n    real x;\n    analog initial x = fa(1.0);\n"
        )
    };
    let under = block("analysis(\"dc\") ? $simparam(\"known\", 2.0) : v");
    let name = block("$simparam(analysis(\"dc\") ? \"known\" : \"other\", 2.0) + v");
    for items in [under, name] {
        assert_eq!(setup_simparam_calls(&format!("{items}{NOT_KEPT}")), (0, 1), "{items}");
        let kept = format!("{items}{KEPT}");
        assert_eq!(calls_of(&kept, false, "simparam"), Err("x".to_owned()), "{items}");
    }
    let default = block("$simparam(\"known\", $abstime) + v");
    assert_eq!(setup_simparam_calls(&format!("{default}{NOT_KEPT}")), (2, 0));
    assert_eq!(calls_of(&format!("{default}{KEPT}"), false, "simparam"), Err("x".to_owned()));
    // a text of the set-up that is compared with one that the analysis chooses
    let text = block(
        "($simparam$str(\"cwd\") == (analysis(\"dc\") ? \"/w\" : \"/v\")) ? 3.0 * v : 5.0 * v",
    );
    assert_eq!(setup_simparam_calls(&format!("{text}{NOT_KEPT}")), (1, 0));
    assert_eq!(calls_of(&format!("{text}{KEPT}"), false, "simparam"), Err("x".to_owned()));
}
