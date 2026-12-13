//! Escaped identifiers (Verilog-AMS 2023, 2.8.1).
//!
//! "Escaped identifiers shall start with the backslash character (\) and end with white space
//! (space, tab, newline, or formfeed). They provide a means of including any of the printable
//! ASCII characters in an identifier" and "Neither the leading backslash character nor the
//! terminating white space is considered to be part of the identifier. Therefore, an escaped
//! identifier \cpu3 is treated the same as a non-escaped identifier cpu3." (2.8.1) "A
//! Verilog-AMS HDL keyword preceded by an escape character is not interpreted as a keyword."
//! (2.8.2)
//!
//! Before, the name of an escaped identifier was its text without the backslash and without
//! its last character: `\cpu3 ` was `cpu` and not `cpu3`, the nets `\n1 ` and `\n2 ` were one
//! net `n` ("multiple discipline declarations for net 'n'"), and `\x ` had a name of no
//! character.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags};

/// A conductance between two nets
type Branch = (f64, &'static str, &'static str);

fn potential(node: &str) -> f64 {
    match node {
        "a" => 1.0,
        "b" => 0.25,
        _ => 0.125 + 0.0625 * node.len() as f64,
    }
}

/// The names of nets: each module has conductances between its nets, and the nodes of the
/// descriptor have the names of the identifiers
pub fn nets() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the declaration of the nets, the statements, the nets (the names of the nodes of the
    // descriptor beside the ports), the conductances
    let cases: [(&str, &[&str], &[&str], &[Branch]); 8] = [
        // the same identifier as the one that is not escaped
        (
            "electrical cpu3;",
            &["I(a, \\cpu3 ) <+ 2m * V(a, cpu3);", "I(\\cpu3 , b) <+ 3m * V(\\cpu3 , b);"],
            &["cpu3"],
            &[(2e-3, "a", "cpu3"), (3e-3, "cpu3", "b")],
        ),
        (
            "electrical \\cpu3 ;",
            &["I(a, cpu3) <+ 2m * V(a, \\cpu3 );", "I(cpu3, b) <+ 3m * V(cpu3, b);"],
            &["cpu3"],
            &[(2e-3, "a", "cpu3"), (3e-3, "cpu3", "b")],
        ),
        // two names that differ in their last character
        (
            "electrical \\n1 , \\n2 ;",
            &[
                "I(a, \\n1 ) <+ 2m * V(a, \\n1 );",
                "I(\\n1 , \\n2 ) <+ 1m * V(\\n1 , \\n2 );",
                "I(\\n2 , b) <+ 3m * V(\\n2 , b);",
            ],
            &["n1", "n2"],
            &[(2e-3, "a", "n1"), (1e-3, "n1", "n2"), (3e-3, "n2", "b")],
        ),
        // a name of one character
        (
            "electrical \\x ;",
            &["I(a, \\x ) <+ 2m * V(a, \\x );", "I(\\x , b) <+ 3m * V(x, b);"],
            &["x"],
            &[(2e-3, "a", "x"), (3e-3, "x", "b")],
        ),
        // the printable characters that no simple identifier has
        (
            "electrical \\net+1 , \\{a,b} , \\***error-condition*** ;",
            &[
                "I(a, \\net+1 ) <+ 2m * V(a, \\net+1 );",
                "I(\\net+1 , \\{a,b} ) <+ 1m * V(\\net+1 , \\{a,b} );",
                "I(\\{a,b} , \\***error-condition*** ) <+ 4m * V(\\{a,b} , \\***error-condition*** );",
                "I(\\***error-condition*** , b) <+ 3m * V(\\***error-condition*** , b);",
            ],
            &["net+1", "{a,b}", "***error-condition***"],
            &[
                (2e-3, "a", "net+1"),
                (1e-3, "net+1", "{a,b}"),
                (4e-3, "{a,b}", "***error-condition***"),
                (3e-3, "***error-condition***", "b"),
            ],
        ),
        // a backslash in the name is a character of it
        (
            "electrical \\net1/\\net2 ;",
            &["I(a, \\net1/\\net2 ) <+ 2m * V(a, \\net1/\\net2 );", "I(\\net1/\\net2 , b) <+ 3m * V(\\net1/\\net2 , b);"],
            &["net1/\\net2"],
            &[(2e-3, "a", "net1/\\net2"), (3e-3, "net1/\\net2", "b")],
        ),
        // a keyword that is escaped is no keyword
        (
            "electrical \\if , \\end ;",
            &[
                "I(a, \\if ) <+ 2m * V(a, \\if );",
                "I(\\if , \\end ) <+ 1m * V(\\if , \\end );",
                "if (1) I(\\end , b) <+ 3m * V(\\end , b);",
            ],
            &["if", "end"],
            &[(2e-3, "a", "if"), (1e-3, "if", "end"), (3e-3, "end", "b")],
        ),
        // ended by a tab, by the end of the line, by a form feed and by a carriage return
        (
            "electrical \\m$1\t;",
            &["I(a, \\m$1\n) <+ 2m * V(a, \\m$1\x0c);", "I(\\m$1\r, b) <+ 3m * V(\\m$1 , b);"],
            &["m$1"],
            &[(2e-3, "a", "m$1"), (3e-3, "m$1", "b")],
        ),
    ];

    for compact in [true, false] {
        for (k, (decls, body, inner, branches)) in cases.iter().enumerate() {
            let what = format!("compact={compact}, case {k}");
            let body: String = body.iter().map(|stmt| format!("        {stmt}\n")).collect();
            let source = format!(
                "`include \"disciplines.vams\"\nmodule top(a, b);\n    inout a, b;\n    electrical \
                 a, b;\n    {decls}\n    analog begin\n{body}    end\nendmodule\n"
            );
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_escaped_nets_{compact}_{k}.va"));
            std::fs::write(&root_file, source)?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == "top")
                .expect("module top was compiled");

            let names: Vec<&str> =
                desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
            let expected: Vec<&str> = ["a", "b"].iter().chain(inner.iter()).copied().collect();
            assert_eq!(names, expected, "{what}: the nodes of the descriptor");

            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            for node in &expected {
                sim.set_voltage(node, potential(node));
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            for node in &expected {
                let i_exp: f64 = branches
                    .iter()
                    .map(|&(g, hi, lo)| {
                        let i = g * (potential(hi) - potential(lo));
                        match () {
                            _ if hi == *node => i,
                            _ if lo == *node => -i,
                            _ => 0.0,
                        }
                    })
                    .sum();
                let i = sim.read_residual(node).0;
                assert!(
                    (i - i_exp).abs() <= 1e-12 * i_exp.abs().max(1e-9),
                    "{what}: {i:e} A leaves {node}, expected {i_exp:e} A"
                );
            }
        }
    }
    Ok(())
}

/// The names of what is no net: a module, a parameter, a variable, a branch, an analog
/// function and a block
pub fn other_names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SOURCE: &str = "`include \"disciplines.vams\"\nmodule \\top+1 (a, b);\n    inout a, \
                          b;\n    electrical a, b;\n    parameter real \\g-1  = 2m;\n    (* desc = \
                          \"twice the potential\" *) real \\v.x ;\n    branch (a, b) \\br+1 ;\n    \
                          analog function real \\f-1 ;\n        input x;\n        real x;\n        \
                          \\f-1  = 2 * x;\n    endfunction\n    analog begin : \\blk.1 \n        real \
                          \\y+1 ;\n        \\y+1  = V(\\br+1 );\n        \\v.x  = \\f-1 (\\y+1 );\n        \
                          I(\\br+1 ) <+ \\g-1  * \\v.x ;\n    end\nendmodule\n";

    for compact in [true, false] {
        let what = format!("compact={compact}");
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_escaped_other_names_{compact}.va"));
        std::fs::write(&root_file, SOURCE)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let names: Vec<&str> = libs.iter().map(|desc| unsafe { osdi_str(desc.name) }).collect();
        assert_eq!(names, ["top+1"], "{what}: the modules of the library");
        let desc = &libs[0];

        // 2 mS and 4 mS times twice the potential of 0.75 V
        for (g, i_exp) in [(None, 3e-3), (Some(4e-3), 6e-3)] {
            let model = desc.new_model();
            if let Some(g) = g {
                model.set_real_param(desc.param_id("g-1"), g);
            }
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 1.0);
            sim.set_voltage("b", 0.25);
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP);
            instance.load_dae(&model, &mut sim);
            let i = sim.read_residual("a").0;
            assert!((i - i_exp).abs() <= 1e-15, "{what}: {i:e} A leaves a, expected {i_exp:e} A");
            let seen = instance.real_opvar(&model, desc.opvar_id("v.x"));
            assert!((seen - 1.5).abs() <= 1e-15, "{what}: v.x is {seen}");
        }
    }
    Ok(())
}
