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
        .build(&mut Rodeo::new())
        .unwrap();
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
    .build(&mut literals)
    .unwrap();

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

/// The modules of ui/vector_branch_twins.va come in pairs as well: `<name>` has a vector
/// branch (Verilog-AMS 2023, 3.12), `<name>_ref` has its elements written out by hand as
/// branches between the nets that they join. A vector branch is declared element by
/// element before anything is lowered, so the two have the same MIR. Which nets an element
/// joins is checked on the item tree (item_tree/vector_branches.va) and on the compiled
/// modules (`vector_branch` in openvaf/tests).
///
/// The same MIR but for the tags of the instructions, which are compared by their order
/// ([`expr_tags_in_order`]).
fn vector_branch_twins_test() -> Result {
    twins(&openvaf_test_data("ui").join("vector_branch_twins.va"), 6, expr_tags_in_order);
    // an element by a path from its module, noise, the unnamed branch beside an element,
    // branches that are declared before their nets, eight elements
    twins(&openvaf_test_data("ui").join("vector_branch_more_twins.va"), 5, expr_tags_in_order);
    Ok(())
}

/// The modules of ui/vector_branch_grammar_twins.va: `<name>` has a vector branch with a
/// part of a bus as a terminal, with a bit that a constant expression selects, or with a
/// range on its name (Verilog-AMS 2023, Syntax 3-9), `<name>_ref` has its elements written
/// out by hand under their names (`\br[5] `). The same MIR, as for the twins of
/// [`vector_branch_twins_test`].
fn vector_branch_grammar_twins_test() -> Result {
    twins(&openvaf_test_data("ui").join("vector_branch_grammar_twins.va"), 10, expr_tags_in_order);
    Ok(())
}

/// The modules of ui/port_branch_bus_twins.va: `<name>` declares a branch for a bus port
/// (Verilog-AMS 2023, 3.12.1: "A port branch is a vector branch if the port identifier is
/// a vector port.") and reads the flow of its elements (`I(pb[1])`), `<name>_ref` reads the
/// flow into the bits of the port (`I(<t[1]>)`). An element is the flow into one bit: the
/// same MIR.
fn port_branch_bus_twins_test() -> Result {
    twins(&openvaf_test_data("ui").join("port_branch_bus_twins.va"), 7, expr_tags_in_order);
    Ok(())
}

/// The modules of ui/port_branch_scalar_twins.va: `<name>` declares a branch for a scalar
/// port and reads its flow (`I(pa)`), `<name>_ref` reads the flow into the port (`I(<a>)`).
/// The same MIR, before the branch of a bus port and with it.
fn port_branch_scalar_twins_test() -> Result {
    twins(&openvaf_test_data("ui").join("port_branch_scalar_twins.va"), 3, expr_tags_in_order);
    Ok(())
}

/// The modules of ui/vector_branch_instance_twins.va: `<name>` has an instance of a module
/// with vector branches, `<name>_ref` is that module written by hand without the instance,
/// with the vector branches of the instance on the nets that its ports are connected to (a
/// part of a bus, or a bus of the instance that is tied to the nets), or with an instance
/// of the module that reads the flow into the bits of a bus port with the port access
/// function. An instance is flattened before anything is lowered: the same MIR.
///
/// What this comparison does not hold: which nets an element joins, and which net a bit of
/// a bus of an instance is tied to. The MIR names no nets of a branch, and the nodes of a
/// tie are numbered anew here ([`nodes_in_order`]). Tried with pairs of modules that differ
/// in one thing: another value in a statement is told apart, and so is one net at two bits
/// against two nets; ties that are exchanged, ties to other nets and a terminal `q[0:1]`
/// against `q[1:0]` are not. Which nets they are is held by the tests of the flattened
/// text (`vector_branch_in_an_instance` and the tests beside it in
/// `openvaf/hir/src/elaborate.rs`) and by the bytes of the library and the numbers of the
/// mock simulator (`in_an_instance`, `in_an_instance_tied` and the tests beside them in
/// `openvaf/openvaf/tests/vector_branch`).
fn vector_branch_instance_twins_test() -> Result {
    twins(&openvaf_test_data("ui").join("vector_branch_instance_twins.va"), 4, nodes_in_order);
    Ok(())
}

/// The MIR text with the tags of its instructions counted anew. The tag of an instruction
/// is the number of the expression that it is lowered from (`@0005`), and `br[2]` is one
/// expression more than `br2`: its index. So the tags of a module with a vector branch are
/// not the tags of its twin, and they are in the same order: the smallest tag of the text
/// becomes `@#0`, the next one `@#1`, and so on.
fn expr_tags_in_order(mir: String) -> String {
    let tag = |line: &str| {
        let (tag, _) = line.strip_prefix('@')?.split_once(' ')?;
        u32::from_str_radix(tag, 16).ok()
    };
    let mut tags: Vec<u32> = mir.lines().filter_map(tag).collect();
    tags.sort_unstable();
    tags.dedup();
    let mut text = String::with_capacity(mir.len());
    for line in mir.lines() {
        let tagged = tag(line).and_then(|tag| tags.binary_search(&tag).ok());
        match (tagged, line.split_once(' ')) {
            (Some(pos), Some((_, inst))) => text.push_str(&format!("@#{pos} {inst}\n")),
            _ => text.push_str(&format!("{line}\n")),
        }
    }
    text
}

/// [`expr_tags_in_order`], with the nodes that the MIR text names numbered anew, in the order
/// in which it names them. A net of an instance that is tied to its net is one node with
/// it, and the MIR names the two by their numbers among the nodes of the file
/// (`collapse_node83_Some(node77)`): those of a module are not those of its twin, and they
/// are in the same order. Numbered so, the text does not say which node is which: two
/// modules that differ only in the nets that their bits are tied to have the same text.
fn nodes_in_order(mir: String) -> String {
    let mir = expr_tags_in_order(mir);
    let mut nodes: Vec<&str> = Vec::new();
    let mut text = String::with_capacity(mir.len());
    let mut rest = mir.as_str();
    while let Some(pos) = rest.find("node") {
        text.push_str(&rest[..pos + 4]);
        rest = &rest[pos + 4..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits != 0 {
            let node = &rest[..digits];
            let number = nodes.iter().position(|it| *it == node).unwrap_or_else(|| {
                nodes.push(node);
                nodes.len() - 1
            });
            text.push_str(&format!("#{number}"));
            rest = &rest[digits..];
        }
    }
    text.push_str(rest);
    text
}

fn genvar_twins(file: &Path, expected_pairs: usize) {
    twins(file, expected_pairs, |mir| mir)
}

/// The modules `<name>` and `<name>_ref` of `file` have the same MIR: the same `text` of it.
fn twins(file: &Path, expected_pairs: usize, text: fn(String) -> String) {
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
        .unwrap()
        .0
        .to_debug_string()
    };

    let mut pairs = 0;
    for module in &modules {
        let twin = module.name(&db);
        let Some(loops) = twin.strip_suffix("_ref") else { continue };
        assert_eq!(text(mir(loops)), text(mir(&twin)), "the MIR of `{loops}` is that of `{twin}`");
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
    .unwrap()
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
    Test::new("vector_branch_twins", &vector_branch_twins_test),
    Test::new("vector_branch_grammar_twins", &vector_branch_grammar_twins_test),
    Test::new("port_branch_bus_twins", &port_branch_bus_twins_test),
    Test::new("port_branch_scalar_twins", &port_branch_scalar_twins_test),
    Test::new("vector_branch_instance_twins", &vector_branch_instance_twins_test),
    Test::new("repeat_count_once", &repeat_count_once_test)
}
