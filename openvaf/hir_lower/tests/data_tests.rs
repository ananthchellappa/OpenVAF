use std::path::Path;

use basedb::lints::LintLevel;
use basedb::AbsPathBuf;
use expect_test::expect_file;
use hir::CompilationDB;
use hir_lower::{MirBuilder, PlaceKind};
use lasso::Rodeo;
use mini_harness::{harness, Result};
use mir::{Block, ControlFlowGraph, Opcode};
use mir_build::FunctionBuilderContext;
use stdx::{ignore_dev_tests, ignore_never, is_va_file, openvaf_test_data, project_root};

fn lower(db: &CompilationDB) {
    let unit = db.compilation_unit();
    let mut ctx = FunctionBuilderContext::default();
    for module in unit.modules(db) {
        let mut required_vars = [].into_iter();
        MirBuilder::new(
            db,
            module,
            &|kind| {
                matches!(kind, PlaceKind::Contribute { .. } | PlaceKind::ImplicitResidual { .. })
            },
            &mut required_vars,
        )
        .with_ctx(&mut ctx)
        .build(&mut Rodeo::new());
    }
}
fn integration_test(dir: &Path) -> Result {
    let name = dir.file_name().unwrap().to_str().unwrap().to_lowercase();
    let main_file = dir.join(format!("{name}.va")).canonicalize().unwrap();
    let db = CompilationDB::new_fs(AbsPathBuf::assert(main_file), &[], &[], &[]).unwrap();
    lower(&db);
    Ok(())
}

fn mir_test(file: &Path) -> Result {
    let db = CompilationDB::new_fs(AbsPathBuf::assert(file.canonicalize().unwrap()), &[], &[], &[])
        .unwrap();
    assert_eq!(db.compilation_unit().test_diagnostics(&db), "");

    let module = db.compilation_unit().modules(&db)[0];
    let mut empty_iter = [].into_iter();
    let mut literals = Rodeo::new();
    let mir = MirBuilder::new(
        &db,
        module,
        &|kind| {
            matches!(
                kind,
                PlaceKind::Contribute { .. }
                    | PlaceKind::ImplicitResidual { .. }
                    | PlaceKind::Var(_)
            )
        },
        &mut empty_iter,
    )
    .build(&mut literals);

    expect_file![file.with_extension("mir")].assert_eq(&mir.0.to_debug_string());
    Ok(())
}

/// The modules of body/genvar_loops.va and of ui/genvar_mir_twins.va come in pairs:
/// `<name>` has analog for-loops on genvars, `<name>_ref` has their passes written out by
/// hand. The loops are unrolled before anything is lowered, so the two have the same MIR.
/// That holds for a module that another module instantiates too: an instance is flattened
/// before its loops are unrolled. The MIR does not name the nodes: which nodes an instance
/// reaches is checked on the compiled modules (`genvar_instance` in openvaf/tests).
fn genvar_twins_test() -> Result {
    genvar_twins(&openvaf_test_data("body").join("genvar_loops.va"), 11);
    genvar_twins(&openvaf_test_data("ui").join("genvar_mir_twins.va"), 7);
    Ok(())
}

fn genvar_twins(file: &Path, expected_pairs: usize) {
    // The modules are lowered without hidden state, and some of them (the DAC and the
    // counters of events) keep a value of an event statement only with it: the two lints
    // that say so are true for them, and turned off as `--allow` does. Every other
    // diagnostic fails the test.
    let lints = [
        ("event_value_not_kept".to_owned(), LintLevel::Allow),
        ("event_value_not_solved".to_owned(), LintLevel::Allow),
    ];
    let db =
        CompilationDB::new_fs(AbsPathBuf::assert(file.canonicalize().unwrap()), &[], &[], &lints)
            .unwrap();
    assert_eq!(db.compilation_unit().test_diagnostics(&db), "");

    let modules = db.compilation_unit().modules(&db);
    let mir = |name: &str| {
        let module = modules
            .iter()
            .find(|module| module.name(&db) == name)
            .unwrap_or_else(|| panic!("module {name} is declared"));
        let mut empty_iter = [].into_iter();
        MirBuilder::new(
            &db,
            *module,
            &|kind| {
                matches!(
                    kind,
                    PlaceKind::Contribute { .. }
                        | PlaceKind::ImplicitResidual { .. }
                        | PlaceKind::Var(_)
                )
            },
            &mut empty_iter,
        )
        .build(&mut Rodeo::new())
        .0
        .to_debug_string()
    };

    let mut pairs = 0;
    for module in &modules {
        let twin = module.name(&db);
        let Some(loops) = twin.strip_suffix("_ref") else { continue };
        assert_eq!(mir(loops), mir(&twin), "the MIR of `{loops}` is that of `{twin}`");
        pairs += 1;
    }
    assert_eq!(pairs, expected_pairs, "pairs of {}", file.display());
}

/// "The repeat and while expressions shall be evaluated once before the execution of any
/// statement in order to determine the number of times, if any, the statements are executed"
/// (Verilog-AMS 2023, 5.9.1). In the MIR of mir/repeat.va the conversion of the count to an
/// integer is the only one of the function, and no pass of the loop runs through its block:
/// that block is in front of the loop, the body of the loop cannot reach it.
fn repeat_count_once_test() -> Result {
    let file = openvaf_test_data("mir").join("repeat.va");
    let db = CompilationDB::new_fs(AbsPathBuf::assert(file.canonicalize().unwrap()), &[], &[], &[])
        .unwrap();
    assert_eq!(db.compilation_unit().test_diagnostics(&db), "");

    let module = db.compilation_unit().modules(&db)[0];
    let mut empty_iter = [].into_iter();
    let func = MirBuilder::new(
        &db,
        module,
        &|kind| matches!(kind, PlaceKind::Contribute { .. } | PlaceKind::Var(_)),
        &mut empty_iter,
    )
    .build(&mut Rodeo::new())
    .0;
    let mut cfg = ControlFlowGraph::new();
    cfg.compute(&func);
    // the blocks that `from` reaches by one branch or more
    let reached = |from: Block| {
        let mut seen = Vec::new();
        let mut todo: Vec<Block> = cfg.succ_iter(from).collect();
        while let Some(bb) = todo.pop() {
            if !seen.contains(&bb) {
                seen.push(bb);
                todo.extend(cfg.succ_iter(bb));
            }
        }
        seen
    };
    let in_loop: Vec<Block> = func.layout.blocks().filter(|bb| reached(*bb).contains(bb)).collect();
    assert!(!in_loop.is_empty(), "the repeat statement is a loop:\n{}", func.to_debug_string());

    let casts: Vec<Block> = func
        .layout
        .blocks()
        .flat_map(|bb| func.layout.block_insts(bb).map(move |inst| (bb, inst)))
        .filter(|(_, inst)| func.dfg.insts[*inst].opcode() == Opcode::FIcast)
        .map(|(bb, _)| bb)
        .collect();
    assert_eq!(casts.len(), 1, "one conversion of the count:\n{}", func.to_debug_string());
    let front = casts[0];
    assert!(!in_loop.contains(&front), "{front} is no block of the loop");
    assert!(
        in_loop.iter().all(|bb| reached(front).contains(bb)),
        "{front} is in front of the loop"
    );
    Ok(())
}

harness! {
    Test::from_dir_filtered("integration", &integration_test, &Path::is_dir, &ignore_dev_tests, &project_root().join("integration_tests")),
    Test::from_dir_filtered("mir", &mir_test, &is_va_file, &ignore_never, &openvaf_test_data("mir")),
    Test::new("genvar_twins", &genvar_twins_test),
    Test::new("repeat_count_once", &repeat_count_once_test)
}
