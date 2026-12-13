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

/// The potential of a node in the checks: another one for every name
fn potential(node: &str) -> f64 {
    match node {
        "a" => 1.0,
        "b" => 0.25,
        _ => {
            let sum: u32 =
                node.bytes().enumerate().map(|(k, c)| (k as u32 + 1) * u32::from(c)).sum();
            0.3 + f64::from(sum % 601) / 1000.0
        }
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
            let body: String = body.iter().map(|stmt| format!("        {stmt}\n")).collect();
            let source = format!(
                "`include \"disciplines.vams\"\nmodule top(a, b);\n    inout a, b;\n    electrical \
                 a, b;\n    {decls}\n    analog begin\n{body}    end\nendmodule\n"
            );
            let what = format!("nets, compact={compact}, case {k}");
            check(
                &what,
                &format!("nets_{compact}_{k}"),
                &source,
                compact,
                &["a", "b"],
                inner,
                branches,
            )?;
        }
    }
    Ok(())
}

/// Compiles `source` and checks its module `top`: the nodes of the descriptor are `ports`
/// and `inner` (the latter in any order), and with a potential at each of them the current
/// that leaves each is that of the conductances `branches`
fn check(
    what: &str,
    file: &str,
    source: &str,
    compact: bool,
    ports: &[&'static str],
    inner: &[&'static str],
    branches: &[Branch],
) -> Result<()> {
    let root_file =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join(format!("openvaf_escaped_{file}.va"));
    std::fs::write(&root_file, source)?;
    let libs = compile_and_load_modules(&root_file, compact);
    let desc = libs
        .iter()
        .find(|desc| unsafe { osdi_str(desc.name) } == "top")
        .expect("module top was compiled");

    let names: Vec<&str> = desc.nodes().iter().map(|node| unsafe { osdi_str(node.name) }).collect();
    assert_eq!(&names[..ports.len()], ports, "{what}: the ports of the descriptor");
    let mut found = names[ports.len()..].to_vec();
    found.sort_unstable();
    let mut expected = inner.to_vec();
    expected.sort_unstable();
    assert_eq!(found, expected, "{what}: the nodes of the descriptor beside the ports");

    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for node in &names {
        sim.set_voltage(node, potential(node));
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    for node in &names {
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
    Ok(())
}

const LEAF: &str = r#"module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1m;
    analog I(p, n) <+ g * V(p, n);
endmodule
"#;

/// Ports with escaped names: 2 mS between them
const ESCAPED_LEAF: &str = r#"module \le-af (\p+ , \n- );
    inout \p+ , \n- ;
    electrical \p+ , \n- ;
    analog I(\p+ , \n- ) <+ 2m * V(\p+ , \n- );
endmodule
"#;

/// A net, a parameter and a variable with escaped names: 1 mS from p to the net and 2 mS
/// from the net to n, times the parameter in mS
const INNER: &str = r#"module inner(p, n);
    inout p, n;
    electrical p, n;
    electrical \m+1 ;
    parameter real \g-1  = 1m;
    real \i.x ;
    analog begin
        \i.x  = \g-1  * V(p, \m+1 );
        I(p, \m+1 ) <+ \i.x ;
        I(\m+1 , n) <+ 2 * \g-1  * V(\m+1 , n);
    end
endmodule
"#;

/// 1 mS from bit 0 and 2 mS from bit 1 of the bus port to n
const BUS2: &str = r#"module bus2(d, n);
    inout [0:1] d;
    inout n;
    electrical [0:1] d;
    electrical n;
    analog begin
        I(d[0], n) <+ 1m * V(d[0], n);
        I(d[1], n) <+ 2m * V(d[1], n);
    end
endmodule
"#;

/// The same with escaped names, and bit 1 selected by a genvar
const ESCAPED_BUS2: &str = r#"module \bus+ (\d* , n);
    inout [0:1] \d* ;
    inout n;
    electrical [0:1] \d* ;
    electrical n;
    genvar i;
    analog begin
        I(\d* [0], n) <+ 1m * V(\d* [0], n);
        for (i = 1; i < 2; i = i + 1)
            I(\d* [i], n) <+ 2m * V(\d* [i], n);
    end
endmodule
"#;

/// Two instances with a net between them, all with escaped names
const NESTED: &str = r#"module \mid+ (p, n);
    inout p, n;
    electrical p, n;
    electrical \c.1 ;
    leaf \u-1 (p, \c.1 ), u2(\c.1 , n);
endmodule
"#;

/// A net with the name of a keyword beside the keyword: 1 mS from p to the net, 2 mS from
/// the net to n
const KEYWORD: &str = r#"module kw(p, n);
    inout p, n;
    electrical p, n;
    electrical \if ;
    parameter integer on = 1;
    analog begin
        if (on)
            I(p, \if ) <+ 1m * V(p, \if );
        I(\if , n) <+ 2m * V(\if , n);
    end
endmodule
"#;

/// Escaped identifiers in a module that has instances: at the ports of an instance, as the
/// names of ports, of what an instantiated module declares, of instances and of modules.
/// The compiler writes such a module as one module without instances and reads that text:
/// in it an escaped identifier is followed by white space, and a name that is made of the
/// name of an instance and a name of its module is escaped where one of the two is.
pub fn at_ports() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the modules, the items of the module top, its nodes beside the ports, the conductances
    let cases: [(&str, String, &str, &[&str], &[Branch]); 14] = [
        // a net at a port, by position and by name
        (
            "net",
            LEAF.to_owned(),
            r"electrical \n$1 ;
    leaf x1(a, \n$1 ), x2(.p(\n$1 ), .n(b));",
            &["n$1"],
            &[(1e-3, "a", "n$1"), (1e-3, "n$1", "b")],
        ),
        // the names of the ports and of the module
        (
            "port_names",
            ESCAPED_LEAF.to_owned(),
            r"electrical mid;
    \le-af  x1(a, mid), x2(.\n- (b), .\p+ (mid));",
            &["mid"],
            &[(2e-3, "a", "mid"), (2e-3, "mid", "b")],
        ),
        // what the instantiated module declares, and a parameter that the instance sets
        (
            "inner_names",
            INNER.to_owned(),
            r"inner x1(a, b);
    inner #(.\g-1 (3m)) x2(a, b);",
            &["x1__m+1", "x2__m+1"],
            &[
                (1e-3, "a", "x1__m+1"),
                (2e-3, "x1__m+1", "b"),
                (3e-3, "a", "x2__m+1"),
                (6e-3, "x2__m+1", "b"),
            ],
        ),
        // the name of the instance
        (
            "instance_name",
            INNER.to_owned(),
            r"inner \x+1 (a, b);",
            &["x+1__m+1"],
            &[(1e-3, "a", "x+1__m+1"), (2e-3, "x+1__m+1", "b")],
        ),
        // a bus: all of it, a bit, a part and in a concatenation
        (
            "bus",
            format!("{LEAF}{BUS2}"),
            r"electrical [0:1] \w+ ;
    bus2 x1(\w+ , b);
    leaf x2(a, \w+ [0]), x3(a, \w+ [1]);
    bus2 x4(\w+ [1:0], b);
    bus2 x5({a, \w+ [0]}, b);",
            &["w+[0]", "w+[1]"],
            &[
                (1e-3, "w+[0]", "b"),
                (2e-3, "w+[1]", "b"),
                (1e-3, "a", "w+[0]"),
                (1e-3, "a", "w+[1]"),
                (1e-3, "w+[1]", "b"),
                (2e-3, "w+[0]", "b"),
                (1e-3, "a", "b"),
                (2e-3, "w+[0]", "b"),
            ],
        ),
        // a bus port, with a bit that a genvar selects, at a bus and at an escaped bus
        (
            "bus_port",
            format!("{LEAF}{ESCAPED_BUS2}"),
            r"electrical [0:1] w;
    electrical [0:1] \v/ ;
    \bus+  x1(w, b);
    leaf x2(a, w[0]), x3(a, w[1]);
    \bus+  x4(\v/ , b);
    leaf x5(a, \v/ [0]), x6(a, \v/ [1]);",
            &["w[0]", "w[1]", "v/[0]", "v/[1]"],
            &[
                (1e-3, "w[0]", "b"),
                (2e-3, "w[1]", "b"),
                (1e-3, "a", "w[0]"),
                (1e-3, "a", "w[1]"),
                (1e-3, "v/[0]", "b"),
                (2e-3, "v/[1]", "b"),
                (1e-3, "a", "v/[0]"),
                (1e-3, "a", "v/[1]"),
            ],
        ),
        // a port that is left open
        (
            "open",
            ESCAPED_LEAF.to_owned(),
            r"\le-af  x1(.\p+ (a)), x2(a, b);",
            &["x1__open__n-"],
            &[(2e-3, "a", "x1__open__n-"), (2e-3, "a", "b")],
        ),
        // a net that is not declared
        (
            "undeclared",
            LEAF.to_owned(),
            r"leaf x1(a, \new+1 ), x2(\new+1 , b);",
            &["new+1"],
            &[(1e-3, "a", "new+1"), (1e-3, "new+1", "b")],
        ),
        // an instance in an instance
        (
            "nested",
            format!("{LEAF}{NESTED}"),
            r"\mid+  \x/1 (a, b);",
            &["x/1__c.1"],
            &[(1e-3, "a", "x/1__c.1"), (1e-3, "x/1__c.1", "b")],
        ),
        // an array of instances
        (
            "array",
            format!("{LEAF}{INNER}"),
            r"electrical [0:1] w;
    inner \x+ [0:1] (w, b);
    leaf y0(a, w[0]), y1(a, w[1]);",
            &["w[0]", "w[1]", "x+_0__m+1", "x+_1__m+1"],
            &[
                (1e-3, "w[0]", "x+_0__m+1"),
                (2e-3, "x+_0__m+1", "b"),
                (1e-3, "w[1]", "x+_1__m+1"),
                (2e-3, "x+_1__m+1", "b"),
                (1e-3, "a", "w[0]"),
                (1e-3, "a", "w[1]"),
            ],
        ),
        // the name of a keyword, in a module that has the keyword
        (
            "keyword",
            KEYWORD.to_owned(),
            r"electrical \end ;
    kw x1(a, \end ), x2(\end , b);",
            &["end", "x1__if", "x2__if"],
            &[
                (1e-3, "a", "x1__if"),
                (2e-3, "x1__if", "end"),
                (1e-3, "end", "x2__if"),
                (2e-3, "x2__if", "b"),
            ],
        ),
        // the same net, escaped and not
        (
            "same",
            LEAF.to_owned(),
            r"electrical mid;
    leaf x1(a, \mid ), x2(mid, b);",
            &["mid"],
            &[(1e-3, "a", "mid"), (1e-3, "mid", "b")],
        ),
        // a name that begins with a backslash
        (
            "backslash_first",
            LEAF.to_owned(),
            r"electrical \\x ;
    leaf x1(a, \\x ), x2(\\x , b);",
            &["\\x"],
            &[(1e-3, "a", "\\x"), (1e-3, "\\x", "b")],
        ),
        // a bracket in the name of a net that is no bit of a bus
        (
            "bracket",
            LEAF.to_owned(),
            r"electrical \a[0] , \w[1:0] ;
    leaf x1(a, \a[0] ), x2(\a[0] , \w[1:0] ), x3(\w[1:0] , b);",
            &["a[0]", "w[1:0]"],
            &[(1e-3, "a", "a[0]"), (1e-3, "a[0]", "w[1:0]"), (1e-3, "w[1:0]", "b")],
        ),
    ];

    for compact in [true, false] {
        for (name, modules, items, inner, branches) in &cases {
            let source = format!(
                "`include \"disciplines.vams\"\n{modules}module top(a, b);\n    inout a, b;\n    \
                 electrical a, b;\n    {items}\nendmodule\n"
            );
            let what = format!("at ports, compact={compact}, {name}");
            let file = format!("at_ports_{compact}_{name}");
            check(&what, &file, &source, compact, &["a", "b"], inner, branches)?;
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
