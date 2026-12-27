//! A port of an instance and the names of the inner scopes of its module.
//!
//! The text of an instance is written into the module that has it: a port of the
//! instantiated module is the net that it is connected to, and the items of the module
//! get the name of the instance in front of their own. A named block or an analog function
//! of that module declares names of its own ("each module instance and named begin-end
//! block define a new branch of the hierarchy", Verilog-AMS 2023, 6.7), and such a name
//! hides what is declared around it. Two things follow, and both are held here against the
//! module that is written out by hand, with a conductance that is worked out by hand:
//!
//! - A name of an inner scope that is spelled like a PORT of its module (`real p;` in a
//!   block of `leaf(p, n)`) is that name inside the scope, and not the net of the port.
//!   Before, the word was written as the net wherever it stood: the name was the name of
//!   the net above (33 S where the text says 37 S beside a variable of that name).
//! - A name of an inner scope that is spelled like a word which the compiler writes into
//!   the text of the instance (the net at a port, the name of the module above in a path)
//!   is written with a name that nothing else has (`x1__a__h0`). Before, the net at the
//!   port was the variable of the block: an error at a line of the text that the compiler
//!   makes.

use super::*;

/// The items `template` of the module `leaf` of an instance. `@p`, `@n` and `@c` stand for
/// its ports, `@m` for its name, and `#` stands in front of each name that the instance
/// has under a name of its own. `by_hand` is `None` for the module itself, and for the
/// items as they are written by hand in the module that has the instance: the name of
/// that module, what stands in front of the names, and the nets at the three ports.
fn items(template: &str, by_hand: Option<(&str, &str, [&str; 3])>) -> String {
    let (module, prefix, [p, n, c]) = by_hand.unwrap_or(("leaf", "", ["p", "n", "c"]));
    let text = template.replace("@p", p).replace("@n", n).replace("@c", c);
    text.replace("@m", module).replace('#', prefix)
}

/// `keep` of the block `block` between the ports `p` and `n`
fn kept(block: &str) -> String {
    format!(
        "    real #keep;\n    analog begin\n{}\n        I(@p, @n) <+ #keep * V(@p, @n);\n    end",
        indent(&[block], "        ")
    )
}

/// The same with a third port `c`, which 0.5 S connect to `n`
fn kept3(block: &str) -> String {
    kept(block).replace("\n    end", "\n        I(@c, @n) <+ 0.5 * V(@c, @n);\n    end")
}

/// The block `lb` with `outer`, and the block `in` in it with `inner` that sets `keep`
fn nested(outer: &str, inner: &str, keep: &str) -> String {
    format!(
        "begin : #lb\n{}\n    begin : in\n{}\n        #keep = {keep};\n    end\nend",
        indent(&[outer], "    "),
        indent(&[inner], "        ")
    )
}

/// A file with `leaf` (the items `template`) and the modules `between`, `top` with the
/// items `top`, and its twin with the items `twin`
fn case(
    name: &str,
    ports: &str,
    template: &str,
    between: &str,
    top: &str,
    twin: &str,
    g: f64,
) -> Case {
    let leaf = module("leaf", ports, &items(template, None));
    Case::new(name, format!("{leaf}{between}"), top, twin, Some(g))
}

/// A name of an inner scope that is spelled like a port of its module is that name, and
/// the port outside of the scope is the net that it is connected to: for a variable, an
/// integer, a parameter, a `localparam`, an array and a block as the name; with the name
/// of the net above in the scope around it, in the scope inside of it and in the same
/// scope; in the block of a genvar loop and in an analog function (a variable, an
/// argument, a block); with the port at a net, at a bit of a bus, at the reference, at a
/// net of the module between, left open, and with two ports at one net; where a bit of a
/// bus port, `$param_given`, the port by the name of its module, a path to the name and a
/// path from the module above stand in such a scope; with 1, 2, 8 and 64 instances, an
/// array of instances, and two and three levels.
pub fn hidden_ports() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let x1 = "    leaf x1(a, b);";
    let by_hand = |template: &str| items(template, Some(("twin", "x1__", ["a", "b", ""])));
    // 7 S of the name that is spelled like the net above and 30 S of the one that hides the
    // port: (the case, the items of the leaf)
    let both = "a + 10.0 * p";
    let forms: Vec<(&str, String)> = vec![
        // the scout's smallest source: 33 S before
        ("around", kept(&nested("real a;\na = 7.0;", "real p;\np = 3.0;", both))),
        // 77 S before
        ("inside", kept(&nested("real p;\np = 3.0;", "real a;\na = 7.0;", both))),
        // "'a' was already declared in this scope" before
        (
            "same_scope",
            kept(&format!("begin : #lb\n    real a, p;\n    a = 7.0;\n    p = 3.0;\n    #keep = {both};\nend")),
        ),
        ("integers", kept(&nested("integer a;\na = 7;", "integer p;\np = 3;", both))),
        ("parameters", kept(&nested("parameter real a = 7.0;", "parameter real p = 3.0;", both))),
        ("localparams", kept(&nested("localparam real a = 7.0;", "localparam real p = 3.0;", both))),
        (
            "arrays",
            kept(&nested(
                "real a[0:1];\na[0] = 7.0;\na[1] = 0.0;",
                "real p[0:1];\np[0] = 3.0;\np[1] = 0.0;",
                "a[0] + 10.0 * p[0]",
            )),
        ),
        (
            "blocks",
            kept(&nested(
                "begin : a\n    parameter real v = 7.0;\nend",
                "begin : p\n    parameter real v = 3.0;\nend",
                "a.v + 10.0 * p.v",
            )),
        ),
        (
            "block_of_a_loop",
            format!(
                "    genvar #i;\n{}",
                kept(
                    "begin : #lb\n    real a;\n    a = 7.0;\n    for (#i = 0; #i < 1; #i = #i + 1) begin : gl\n        \
                     real p;\n        p = 3.0;\n        #keep = a + 10.0 * p;\n    end\nend"
                )
            ),
        ),
        // a variable of a function and a variable of its block: 77 S before
        (
            "function_variable",
            "    analog function real #f;\n        input x;\n        real x, p;\n        begin\n            p = 3.0;\n            \
             begin : fb\n                real a;\n                a = 7.0;\n                #f = (a + 10.0 * p) * x;\n            \
             end\n        end\n    endfunction\n    analog I(@p, @n) <+ #f(1.0) * V(@p, @n);"
                .to_owned(),
        ),
        // "write to input function argument 'a'" before
        (
            "function_argument",
            "    analog function real #f;\n        input x, p;\n        real x, p, a;\n        begin\n            a = 7.0;\n            \
             #f = (a + 10.0 * p) * x;\n        end\n    endfunction\n    analog I(@p, @n) <+ #f(1.0, 3.0) * V(@p, @n);"
                .to_owned(),
        ),
        // 33 S before
        (
            "function_block",
            "    analog function real #f;\n        input x;\n        real x, a;\n        begin\n            a = 7.0;\n            \
             begin : fb\n                real p;\n                p = 3.0;\n                #f = (a + 10.0 * p) * x;\n            \
             end\n        end\n    endfunction\n    analog I(@p, @n) <+ #f(1.0) * V(@p, @n);"
                .to_owned(),
        ),
    ];
    let mut cases: Vec<Case> = forms
        .iter()
        .map(|(name, template)| case(name, "p, n", template, "", x1, &by_hand(template), 37.0))
        .collect();

    // the port by the name of its module in the scope that hides it (100 S), a path to
    // the name, and a path to it from the module above (300 S)
    let by_module = kept(
        "begin : #lb\n    real p;\n    p = 3.0;\n    #keep = 7.0 + 10.0 * p;\n    I(@m.@p, @n) <+ 100.0 * V(@m.@p, @n);\nend",
    );
    cases.push(case(
        "port_by_the_name_of_the_module",
        "p, n",
        &by_module,
        "",
        x1,
        &by_hand(&by_module),
        137.0,
    ));
    let by_path = kept(
        "begin : #lb\n    real a;\n    a = 7.0;\n    begin : in\n        parameter real p = 3.0;\n    end\nend\nbegin : \
         #lc\n    real a;\n    a = 7.0;\n    #keep = a + 10.0 * #lb.in.p;\nend",
    );
    cases.push(case("path_to_the_name", "p, n", &by_path, "", x1, &by_hand(&by_path), 37.0));
    let params = kept(&nested("real a;\na = 7.0;", "parameter real p = 3.0;", both));
    let read_above = "analog I(a, b) <+ 100.0 * x1.lb.in.p * V(a, b);";
    cases.push(case(
        "path_from_the_module_above",
        "p, n",
        &params,
        "",
        &format!("{x1}\n    {read_above}"),
        &format!("{}\n    {}", by_hand(&params), read_above.replace("x1.lb", "x1__lb")),
        337.0,
    ));
    // `$param_given` of a parameter of the block is that of the block: 5 S of it, 4 S of
    // the parameter that the instantiation gives (19 S before)
    let given = "    parameter real #g = 2.0;\n    real #keep;\n    analog begin\n        begin : #lb\n            parameter \
                 real #g = 5.0;\n            #keep = #g + 10.0 * $param_given(#g);\n        end\n        I(@p, @n) <+ (#keep + \
                 #g) * V(@p, @n);\n    end";
    cases.push(case(
        "param_given_of_a_parameter_of_the_block",
        "p, n",
        given,
        "",
        "    leaf #(.g(4.0)) x1(a, b);",
        &by_hand(given).replacen("x1__g = 2.0", "x1__g = 4.0", 1),
        9.0,
    ));

    // the port `c` at a net, at a bit of a bus, at the reference, at a net of the module
    // between, left open, and at the net of the port `p`: (the case, the name in the block
    // around, the modules between, the items of `top` and of the twin in front of the
    // instance, the instantiation, the name of the instance and the net at `c`, the value)
    let three = |around: &str| {
        kept3(&nested(
            &format!("real {around};\n{around} = 7.0;"),
            "real c;\nc = 3.0;",
            &format!("{around} + 10.0 * c"),
        ))
    };
    let mid = module("mid", "p, n", "    electrical m;\n    leaf y(p, n, m);");
    let connections = [
        ("at_a_net", "k", "", "    electrical k;\n", "leaf x1(a, b, k);", ("x1__", "k"), 37.0),
        // the block has the name of the bus: it is written by hand with another one
        (
            "at_a_bit_of_a_bus",
            "#w",
            "",
            "    electrical [0:1] w;\n",
            "leaf x1(a, b, w[1]);",
            ("x1__", "w[1]"),
            37.0,
        ),
        (
            "at_the_reference",
            "g",
            "",
            "    electrical g;\n    ground g;\n",
            "leaf x1(a, b, g);",
            ("x1__", "g"),
            37.0,
        ),
        (
            "at_a_net_of_the_module_between",
            "x1__m",
            mid.as_str(),
            "",
            "mid x1(a, b);",
            ("x1__y__", "x1__m"),
            37.0,
        ),
        ("left_open", "k", "", "", "leaf x1(a, b);", ("x1__", "x1__open__c"), 37.0),
        ("at_the_net_of_another_port", "a", "", "", "leaf x1(a, b, a);", ("x1__", "a"), 37.5),
    ];
    for (name, around, between, nets, inst, (prefix, net), g) in connections {
        let template = three(around);
        // the net of the module between, and the one of the open port, by hand
        let made = match name {
            "at_a_net_of_the_module_between" | "left_open" => format!("    electrical {net};\n"),
            _ => String::new(),
        };
        let twin = items(&template, Some(("twin", prefix, ["a", "b", net])));
        cases.push(case(
            name,
            "p, n, c",
            &template,
            between,
            &format!("{nets}    {inst}"),
            &format!("{nets}{made}{twin}"),
            g,
        ));
    }
    // a bit of the bus port `c` under an array of the block with its name, beside an array
    // around it with the name of the bus above (33 S before)
    let bus = "    real #keep;\n    analog begin\n        begin : #lb\n            real #w[0:1];\n            #w[0] = 7.0;\n            \
               #w[1] = 0.0;\n            begin : in\n                real c[0:1];\n                c[0] = 3.0;\n                c[1] = \
               0.0;\n                #keep = #w[0] + 10.0 * c[0];\n            end\n        end\n        I(@p, @n) <+ #keep * V(@p, \
               @n);\n        I(@c[0], @n) <+ 0.5 * V(@c[0], @n);\n        I(@c[1], @n) <+ 0.5 * V(@c[1], @n);\n    end";
    let bus_leaf = format!(
        "module leaf(p, n, c);\n    inout p, n;\n    inout [0:1] c;\n    electrical p, n;\n    electrical [0:1] c;\n{}\nendmodule\n",
        items(bus, None)
    );
    cases.push(Case::new(
        "bit_of_a_bus_port",
        bus_leaf,
        "    electrical [0:1] w;\n    leaf x1(a, b, w);",
        &format!(
            "    electrical [0:1] w;\n{}",
            items(bus, Some(("twin", "x1__", ["a", "b", "w"])))
        ),
        Some(37.0),
    ));

    // 2, 8 and 64 instances, an array of instances, and two and three levels; the port of
    // the module between has the name that the block of the leaf declares
    let around = &forms[0].1;
    for count in [2, 8, 64] {
        let insts: Vec<String> = (1..=count).map(|k| format!("    leaf x{k}(a, b);")).collect();
        let twins: Vec<String> = (1..=count)
            .map(|k| items(around, Some(("twin", &format!("x{k}__"), ["a", "b", ""]))))
            .collect();
        let name = format!("instances_{count}");
        cases.push(case(
            &name,
            "p, n",
            around,
            "",
            &insts.join("\n"),
            &twins.join("\n"),
            37.0 * count as f64,
        ));
    }
    let of = |prefix: &str| items(around, Some(("twin", prefix, ["a", "b", ""])));
    cases.push(case(
        "array_of_instances",
        "p, n",
        around,
        "",
        "    leaf x[0:1](a, b);",
        &format!("{}\n{}", of("x_0__"), of("x_1__")),
        74.0,
    ));
    let between = module("mid", "a, n", "    leaf y(a, n);");
    cases.push(case(
        "two_levels",
        "p, n",
        around,
        &between,
        "    mid x1(a, b);",
        &of("x1__y__"),
        37.0,
    ));
    let between = format!(
        "{}{}",
        module("mid", "p, n", "    leaf y(p, n);"),
        module("mid2", "p, n", "    mid z(p, n);")
    );
    cases.push(case(
        "three_levels",
        "p, n",
        around,
        &between,
        "    mid2 x1(a, b);",
        &of("x1__z__y__"),
        37.0,
    ));

    let mut found = Found::default();
    check("hidden_ports", &cases, &mut found)?;
    found.conclude()
}

/// A name of an inner scope of an instantiated module that is spelled like a word which is
/// written into the text of its instance is written with a name of the instance: the net
/// at a port in a scope that reads the port or contributes to it (a variable, an integer,
/// a parameter, a `localparam`, an array, a block; declared in that scope or around it; the
/// block of a genvar loop), a bus of the module above, the name of the module above beside
/// a path with the name of the module (in a block and in a function), and the net that a
/// path to a port of an instance below leads to; with 1, 2, 8 and 64 instances, an array of
/// instances, two and three levels, and two instances of which one has the net. A name
/// that such a scope does not meet stays. (The new name is the name of nothing else: see
/// [`made_names`].)
pub fn written_words() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let x1 = "    leaf x1(a, b);";
    let by_hand = |template: &str| items(template, Some(("twin", "x1__", ["a", "b", ""])));
    // 30 S between the ports, and `block`
    let beside = |block: &str| {
        format!(
            "    analog begin\n{}\n        I(@p, @n) <+ 30.0 * V(@p, @n);\n    end",
            indent(&[block], "        ")
        )
    };
    // the block `lb` with the declaration `decl` and the statements `stmts`: 7 S of `a`
    let lb =
        |decl: &str, stmts: &str| format!("begin : #lb\n{}\nend", indent(&[decl, stmts], "    "));
    let reads = "I(@p, @n) <+ #a * V(@p, @n);";
    let variable = beside(&lb("real #a;", &format!("#a = 7.0;\n{reads}")));
    let forms: Vec<(&str, String)> = vec![
        ("variable", variable.clone()),
        ("integer", beside(&lb("integer #a;", &format!("#a = 7;\n{reads}")))),
        ("parameter", beside(&lb("parameter real #a = 7.0;", reads))),
        ("localparam", beside(&lb("localparam real #a = 7.0;", reads))),
        (
            "array",
            beside(&lb("real #a[0:1];", "#a[0] = 7.0;\n#a[1] = 0.0;\nI(@p, @n) <+ #a[0] * V(@p, @n);")),
        ),
        (
            "block",
            beside(&lb("", "begin : #a\n    parameter real v = 7.0;\nend\nI(@p, @n) <+ #a.v * V(@p, @n);")),
        ),
        ("declared_around", beside(&lb("real #a;", &format!("#a = 7.0;\nbegin : in\n    {reads}\nend")))),
        (
            "block_of_a_loop",
            format!(
                "    genvar #i;\n{}",
                beside(&format!(
                    "for (#i = 0; #i < 1; #i = #i + 1) begin : #gl\n    real #a;\n    #a = 7.0;\n    {reads}\nend"
                ))
            ),
        ),
        // the scope that reads the port does not declare the name: it stays
        (
            "declared_inside",
            kept(&nested("I(@p, @n) <+ 30.0 * V(@p, @n);", "real a;\na = 7.0;", "a")),
        ),
        ("not_read", kept("begin : #lb\n    real a;\n    a = 7.0;\n    #keep = a + 30.0;\nend")),
    ];
    let mut cases: Vec<Case> = forms
        .iter()
        .map(|(name, template)| case(name, "p, n", template, "", x1, &by_hand(template), 37.0))
        .collect();

    // a bus of the module above: at the port `c` (7 S to `n`), and with no port at it
    let at_c = "    analog begin\n        begin : #lb\n            real #w;\n            #w = 7.0;\n            I(@c, @n) <+ #w * \
                V(@c, @n);\n        end\n        I(@p, @n) <+ 37.0 * V(@p, @n);\n    end";
    cases.push(case(
        "bus_above_at_a_port",
        "p, n, c",
        at_c,
        "",
        "    electrical [0:1] w;\n    leaf x1(a, b, w[1]);",
        &format!(
            "    electrical [0:1] w;\n{}",
            items(at_c, Some(("twin", "x1__", ["a", "b", "w[1]"])))
        ),
        37.0,
    ));
    let no_port = kept("begin : #lb\n    real #w;\n    #w = 7.0;\n    #keep = #w + 30.0;\nend");
    let bus = "    electrical [0:1] w;\n";
    let load = "    analog begin\n        I(w[0], b) <+ 0.5 * V(w[0], b);\n        I(w[1], b) <+ 0.5 * V(w[1], b);\n    end";
    cases.push(case(
        "bus_above_at_no_port",
        "p, n",
        &no_port,
        "",
        &format!("{bus}{x1}\n{load}"),
        &format!("{bus}{}\n{load}", by_hand(&no_port)),
        37.0,
    ));

    // the name of the module above, beside a path with the name of the module: 2 S of the
    // parameter and 700 S of the name, in a block and in a function
    let top_in_block = "    parameter real #g = 2.0;\n    analog begin\n        begin : #lb\n            real top;\n            top = \
                        7.0;\n            I(@p, @n) <+ (@m.#g + 100.0 * top) * V(@p, @n);\n        end\n    end";
    cases.push(case(
        "name_of_the_module_above",
        "p, n",
        top_in_block,
        "",
        x1,
        &by_hand(top_in_block),
        702.0,
    ));
    let top_in_function = "    parameter real #g = 2.0;\n    analog function real #f;\n        input x;\n        real x, top;\n        \
                           begin\n            top = 7.0;\n            #f = (@m.#g + 100.0 * top) * x;\n        end\n    \
                           endfunction\n    analog I(@p, @n) <+ #f(1.0) * V(@p, @n);";
    cases.push(case(
        "name_of_the_module_above_in_a_function",
        "p, n",
        top_in_function,
        "",
        x1,
        &by_hand(top_in_function),
        702.0,
    ));

    // A path to a port of an instance below, in a block with a variable that has the name
    // of the net above: 2 S of the leaf, 30 S of the block and 3 S of its variable. In the
    // module between, and in the module that is flattened itself.
    let plain = module("leaf", "p, n", "    analog I(p, n) <+ 2.0 * V(p, n);");
    let with_path = |p: &str, n: &str| {
        format!(
            "    real keep;\n    leaf y({p}, {n});\n    analog begin\n        begin : mb\n            real a;\n            a = \
             3.0;\n            keep = a;\n            I(y.p, {n}) <+ 30.0 * V(y.p, {n});\n        end\n        I({p}, {n}) <+ keep * \
             V({p}, {n});\n    end"
        )
    };
    let path_by_hand = |x: &str, a: &str| {
        format!(
            "    real {x}keep;\n    analog I(a, b) <+ 2.0 * V(a, b);\n    analog begin\n        begin : {x}mb\n            real \
             {a};\n            {a} = 3.0;\n            {x}keep = {a};\n            I(a, b) <+ 30.0 * V(a, b);\n        end\n        \
             I(a, b) <+ {x}keep * V(a, b);\n    end"
        )
    };
    cases.push(Case::new(
        "path_in_the_module_between",
        format!("{plain}{}", module("mid", "p, n", &with_path("p", "n"))),
        "    mid x1(a, b);",
        &path_by_hand("x1__", "x1__a"),
        Some(35.0),
    ));
    cases.push(Case::new(
        "path_in_the_module_that_is_flattened",
        plain,
        &with_path("a", "b"),
        &path_by_hand("", "a_"),
        Some(35.0),
    ));

    // 2, 8 and 64 instances, an array of instances, two and three levels
    for count in [2, 8, 64] {
        let insts: Vec<String> = (1..=count).map(|k| format!("    leaf x{k}(a, b);")).collect();
        let twins: Vec<String> = (1..=count)
            .map(|k| items(&variable, Some(("twin", &format!("x{k}__"), ["a", "b", ""]))))
            .collect();
        let name = format!("instances_{count}");
        cases.push(case(
            &name,
            "p, n",
            &variable,
            "",
            &insts.join("\n"),
            &twins.join("\n"),
            37.0 * count as f64,
        ));
    }
    let of = |prefix: &str| items(&variable, Some(("twin", prefix, ["a", "b", ""])));
    cases.push(case(
        "array_of_instances",
        "p, n",
        &variable,
        "",
        "    leaf x[0:1](a, b);",
        &format!("{}\n{}", of("x_0__"), of("x_1__")),
        74.0,
    ));
    let between = module("mid", "p, n", "    leaf y(p, n);");
    cases.push(case(
        "two_levels",
        "p, n",
        &variable,
        &between,
        "    mid x1(a, b);",
        &of("x1__y__"),
        37.0,
    ));
    let between = format!("{between}{}", module("mid2", "p, n", "    mid z(p, n);"));
    cases.push(case(
        "three_levels",
        "p, n",
        &variable,
        &between,
        "    mid2 x1(a, b);",
        &of("x1__z__y__"),
        37.0,
    ));
    // the instance `x2` is at the net `c`: its block keeps its name
    let mut differ = case(
        "two_instances_one_at_the_net",
        "p, n",
        &variable,
        "",
        "    leaf x1(a, b);\n    leaf x2(c, b);",
        &format!(
            "{}\n{}",
            of("x1__"),
            items(
                &variable.replace('#', "x2__").replace("x2__a", "a"),
                Some(("twin", "", ["c", "b", ""]))
            )
        ),
        37.0,
    );
    differ.ports = "a, b, c";
    cases.push(differ);

    let mut found = Found::default();
    check("written_words", &cases, &mut found)?;

    found.conclude()
}

/// What the tests of the names of the inner scopes did not have: a bus, an alias parameter
/// and a genvar as the item of the instance that a name of a block is spelled like; a
/// named block under an `if`, an `else`, a `case` and an event; and the second error that
/// follows the error of a name that is spelled like an element of an array of strings,
/// where the piece that it marks is the literal beside the name.
pub fn inner_names_more() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let x1 = "    leaf x1(a, b);";
    let both = |item: &str, flat: &str| {
        format!(
            "{item} of instance 'x1' (module 'leaf') and variable '{flat}' of block 'lb' of module 'leaf' both have the name \
             '{flat}' where the instances are flattened: rename the instance or that item of the module"
        )
    };
    // the block `lb` behind `head`, with a variable `name` that is 7 S between the ports
    let lb = |head: &str, name: &str| {
        format!("{head}begin : lb\n            real {name};\n            {name} = 7.0;\n            I(p, n) <+ {name} * V(p, n);\n        end")
    };
    let analog = |stmt: &str| format!("    analog begin\n        {stmt}\n    end");
    const PAR: &str = "    parameter real g = 2.0;\n";
    // (the case, the items of the leaf, the message)
    let refused: Vec<(&str, String, String)> = vec![
        (
            "bus",
            format!("    electrical [0:1] bw;\n{}", analog(&lb("", "x1__bw"))),
            both("bus 'bw'", "x1__bw"),
        ),
        (
            "alias_parameter",
            format!("{PAR}    aliasparam ag = g;\n{}", analog(&lb("", "x1__ag"))),
            both("alias parameter 'ag'", "x1__ag"),
        ),
        (
            "genvar",
            format!("    genvar i;\n{}", analog(&lb("", "x1__i"))),
            both("genvar 'i'", "x1__i"),
        ),
        (
            "under_if",
            format!("{PAR}{}", analog(&lb("if (g > 1.0) ", "x1__g"))),
            both("parameter 'g'", "x1__g"),
        ),
        (
            "under_else",
            format!(
                "{PAR}{}",
                analog(&lb(
                    "if (g > 3.0)\n            I(p, n) <+ V(p, n);\n        else ",
                    "x1__g"
                ))
            ),
            both("parameter 'g'", "x1__g"),
        ),
        (
            "under_case",
            format!(
                "{PAR}{}",
                analog(&format!("case (1)\n            1: {}\n        endcase", lb("", "x1__g")))
            ),
            both("parameter 'g'", "x1__g"),
        ),
        // no contribution stands under an event: the block sets a variable of the module
        (
            "under_event",
            format!(
                "{PAR}    real keep;\n{}",
                analog(&format!(
                    "{}\n        I(p, n) <+ keep * V(p, n);",
                    lb("@(initial_step) ", "x1__g")
                        .replace("I(p, n) <+ x1__g * V(p, n);", "keep = x1__g;")
                ))
            ),
            both("parameter 'g'", "x1__g"),
        ),
    ];
    let mut found = Found::default();
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        for (name, leaf, message) in &refused {
            found.checks += 1;
            let src = format!(
                "`include \"disciplines.vams\"\n{}{}",
                module("leaf", "p, n", leaf),
                module("top", "a, b", x1)
            );
            let how = Refused::At(message, line_of(&src, x1), 10);
            if let Some(what) = not_refused(&format!("inner_names_more_{name}"), &src, mode, how)? {
                found.wrong.push(format!("{name}{way}: {what}"));
            }
        }
    }
    // the name of the block `blk` is the error; the comparison beside it is right, and the
    // literal of it is marked once more
    let strings = "`include \"disciplines.vams\"\nmodule one(a, b);\n    inout a, b;\n    electrical a, b;\n    parameter string \
                   sa[0:1] = '{\"p\", \"q\"};\n    analog begin : blk\n        real \\sa[1] ;\n        \\sa[1]  = 7.0;\n        I(a, b) \
                   <+ ((sa[1] == \"q\" ? 1.0 : 2.0) + 100.0 * \\sa[1] ) * V(a, b);\n    end\nendmodule\n";
    let errors = vec![
        (
            "the name 'sa[1]' of block 'blk' is spelled like an element of the array 'sa', which is declared in module \
             'one'"
                .to_owned(),
            7,
            14,
        ),
        ("type mismatch: expected real value but found string literal".to_owned(), 9, 31),
    ];
    check_errors(
        "inner_names_more",
        &[("string_literal".to_owned(), strings.to_owned(), errors)],
        &mut found,
    )?;
    found.conclude()
}

/// The items of a module that is `g` S between `p` and `n` by a variable, with `ch` twice
/// at a place of the kind `place` around the statement that sets the variable (the
/// variable itself has `ch` in its name for an escaped name); and what stands in front of
/// the modules of the file for it
fn host(place: &str, ch: &str, g: &str, p: &str, n: &str) -> (String, String) {
    let var = if place == "escaped name" { format!("\\h{ch}k ") } else { "hk".to_owned() };
    let set = format!("{var} = {g};");
    let (decl, stmts, head) = match place {
        "line comment" => (String::new(), format!("// {ch}\n{set}\n// {ch}"), String::new()),
        "block comment" => (String::new(), format!("/* {ch} */ {set} /* {ch} */"), String::new()),
        "string" => {
            (String::new(), format!("$strobe(\"{ch}\");\n{set}\n$strobe(\"{ch}\");"), String::new())
        }
        "attribute" => (
            format!("    (* d1 = \"{ch}\" *) real h1;\n    (* d2 = \"{ch}\" *) real h2;\n"),
            set,
            String::new(),
        ),
        "macro" => (
            String::new(),
            format!("$strobe(`MSG);\n{set}\n$strobe(`MSG);"),
            format!("`define MSG \"{ch}\"\n"),
        ),
        _ => (String::new(), set, String::new()),
    };
    let items = format!(
        "{decl}    real {var};\n    analog begin\n{}\n        I({p}, {n}) <+ {var} * V({p}, {n});\n    end",
        indent(&[stmts.as_str()], "        ")
    );
    (items, head)
}

/// `leaf` in `mid` (its instance `y`) in `top` (its instances `x1` to `x<count>`), which
/// are 9 S, 100 S and 300 S between their two ports. The module `at` of the three has `ch`
/// at a place of the kind `place`, see [`host`]. The twin has the conductances by hand.
fn with_text(name: &str, at: usize, place: &str, ch: &str, count: usize) -> Case {
    const G: [&str; 3] = ["9.0", "100.0", "300.0"];
    let plain = |g: &str, p: &str, n: &str| format!("    analog I({p}, {n}) <+ {g} * V({p}, {n});");
    let mut head = String::new();
    let mut of = |k: usize, p: &str, n: &str| {
        if k != at {
            return plain(G[k], p, n);
        }
        let (items, front) = host(place, ch, G[k], p, n);
        head = front;
        items
    };
    let leaf = module("leaf", "p, n", &of(0, "p", "n"));
    let mid = module("mid", "p, n", &format!("    leaf y(p, n);\n{}", of(1, "p", "n")));
    let insts: Vec<String> = (1..=count).map(|k| format!("    mid x{k}(a, b);")).collect();
    let top = format!("{}\n{}", insts.join("\n"), of(2, "a", "b"));
    let mut twin: Vec<String> = Vec::new();
    for _ in 0..count {
        twin.extend([plain(G[0], "a", "b"), plain(G[1], "a", "b")]);
    }
    twin.push(plain(G[2], "a", "b"));
    let g = 300.0 + 109.0 * count as f64;
    Case::new(name, format!("{head}{leaf}{mid}"), &top, &twin.join("\n"), Some(g))
}

/// A comment, a string and a name are no code: whatever character stands in one, the
/// module with the instance is the module that is written out by hand. Before, the
/// character U+0004 in a file with an instantiation was read as the beginning or the end
/// of a name of an inner scope (the statements between two of them were lost: 0 S for
/// 409 S, errors at lines of the text that the compiler makes, a panic), and U+0001 as the
/// beginning or the end of a path into an instance (the file was refused with a path that
/// it does not have; with U+0002 in the name of an instance, a path led into another
/// instance: 14 S for 18 S).
///
/// The characters U+0001 to U+0004, U+007F, a letter that is not ASCII and one of a
/// private use area; in a line comment, a block comment, a string, an attribute, the text
/// of a macro, an escaped name and an include file; in the leaf, in the module between and
/// in the module above; with 1, 2, 8 and 64 instances; the sources of the review that
/// found it; names of instances with such a character and paths into them.
pub fn no_marks() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const PLACES: [&str; 6] =
        ["line comment", "block comment", "string", "attribute", "macro", "escaped name"];
    const MODULES: [&str; 3] = ["leaf", "between", "above"];
    let mut cases: Vec<Case> = Vec::new();
    for (ch, said) in [("\u{4}", "u0004"), ("\u{1}", "u0001")] {
        for (at, module) in MODULES.iter().enumerate() {
            for place in PLACES {
                let name = format!("{said}_{}_{module}", place.replace(' ', "_"));
                cases.push(with_text(&name, at, place, ch, 1));
            }
        }
        for count in [2, 8, 64] {
            let name = format!("{said}_instances_{count}");
            cases.push(with_text(&name, 0, "line comment", ch, count));
        }
    }
    let others = [
        ("\u{2}", "u0002"),
        ("\u{3}", "u0003"),
        ("\u{7f}", "u007f"),
        ("é", "u00e9"),
        ("\u{e000}", "ue000"),
    ];
    for (k, (ch, said)) in others.iter().enumerate() {
        for (at, module) in MODULES.iter().enumerate() {
            let place = PLACES[(k + 2 * at) % PLACES.len()];
            let name = format!("{said}_{}_{module}", place.replace(' ', "_"));
            cases.push(with_text(&name, at, place, ch, 1));
        }
    }
    // every character of the basic plane in one comment: the compiler looks for a character
    // that the file does not have, and read the file once for each one that it has
    let plane: String = ('\u{1}'..='\u{ffff}').collect();
    cases.push(with_text("every_character_of_the_basic_plane", 0, "block comment", &plane, 1));

    // The sources of the review, with the port `c` at the net `b` and without the 0.5 S at
    // it: `~` stands for U+0004. (the case, the items of the leaf)
    let x1 = "    leaf x1(a, b, b);";
    let by_hand = |template: &str| items(template, Some(("twin", "x1__", ["a", "b", "b"])));
    let reviewed: Vec<(&str, String)> = vec![
        (
            "no_inner_scope",
            "    real #keep;\n    analog begin\n        // ~\n        #keep = 409.0;\n        // ~\n        I(@p, @n) <+ #keep * \
             V(@p, @n);\n    end"
                .to_owned(),
        ),
        (
            "block_without_names",
            kept("begin : #lb\n    real q;\n    // ~\n    q = 1.0;\n    #keep = 409.0;\n    // ~\nend"),
        ),
        (
            "comment_in_front_of_the_hiding_block",
            kept(&nested(
                "real k;\n// one mark ~ in a comment\nk = 9.0;",
                "real c;\nc = 4.0;",
                "k + 100.0 * c",
            )),
        ),
        (
            "comments_around_a_new_name",
            kept("begin : #lb\n    real #b;\n    // ~\n    #b = 9.0;\n    #keep = #b + 400.0 + 3.0 * V(@c, @n);\n    // ~\nend"),
        ),
        (
            "end_of_line_comments_each_statement",
            kept("#keep = 9.0; // a ~\n#keep = #keep + 400.0; // b ~\n#keep = #keep + 0.0; // c"),
        ),
        (
            "around_a_parameter",
            format!("    parameter real #g = 2.0;\n{}", kept("// ~\n#keep = 407.0 + #g;\n// ~")),
        ),
        ("one_in_a_comment", kept("// ~\n#keep = 409.0;")),
        ("two_in_one_string", kept("$strobe(\"~ g ~\");\n#keep = 409.0;")),
        ("two_in_one_comment", kept("// ~ note ~\n#keep = 409.0;")),
        ("two_comments_behind_two_statements", kept("#keep = 400.0; // ~\n#keep = #keep + 9.0; // ~")),
    ];
    for (name, template) in &reviewed {
        let template = template.replace('~', "\u{4}");
        cases.push(case(name, "p, n, c", &template, "", x1, &by_hand(&template), 409.0));
    }
    // around a path in the module above (2 S of the parameter), and a file with no instance
    let with_g = format!("    parameter real #g = 2.0;\n{}", kept("#keep = 407.0;"));
    let path = "    analog begin\n        // \u{4}\n        I(a, b) <+ x1.g * V(a, b);\n        // \u{4}\n    end";
    cases.push(case(
        "around_a_path_above",
        "p, n, c",
        &with_g,
        "",
        &format!("{x1}\n{path}"),
        &format!("{}\n{}", by_hand(&with_g), path.replace("x1.g", "x1__g")),
        409.0,
    ));
    let alone = kept("// \u{4}\n#keep = 409.0;\n// \u{4}");
    let alone = items(&alone, Some(("top", "", ["a", "b", "b"])));
    cases.push(Case::new("no_instance", String::new(), &alone, &alone, Some(409.0)));

    // the leaf with its items in an include file
    for (ch, said) in [("\u{4}", "u0004"), ("\u{1}", "u0001")] {
        let file = format!("openvaf_instance_arrays_no_marks_{said}.inc");
        let (text, _) = host("line comment", ch, "37.0", "p", "n");
        std::fs::write(std::env::temp_dir().join(&file), text)?;
        cases.push(Case::new(
            &format!("{said}_include_file"),
            format!("module leaf(p, n);\n    inout p, n;\n    electrical p, n;\n`include \"{file}\"\nendmodule\n"),
            "    leaf x1(a, b);",
            "    analog I(a, b) <+ 37.0 * V(a, b);",
            Some(37.0),
        ));
    }

    // an instance whose escaped name has the character, and a path into it: 9 S of the
    // instance, 9 S and 391 S of the module above
    let with_g =
        module("leaf", "p, n", "    parameter real g = 9.0;\n    analog I(p, n) <+ g * V(p, n);");
    for (ch, said) in
        [("\u{1}", "u0001"), ("\u{2}", "u0002"), ("\u{3}", "u0003"), ("\u{4}", "u0004")]
    {
        let inst = format!("\\x{ch}1 ");
        let g = format!("\\x{ch}1__g ");
        cases.push(Case::new(
            &format!("{said}_in_the_name_of_an_instance"),
            with_g.clone(),
            &format!("    leaf {inst}(a, b);\n    analog I(a, b) <+ ({inst}.g + 391.0) * V(a, b);"),
            &format!(
                "    parameter real {g} = 9.0;\n    analog I(a, b) <+ {g} * V(a, b);\n    analog I(a, b) <+ ({g} + 391.0) * V(a, b);"
            ),
            Some(409.0),
        ));
    }
    // the instance `x<U+0002>y` beside an instance `x` with a block `y` that has a
    // parameter of that name (5 S, which nothing reads): 9 S and 9 S
    let blk = module(
        "blk",
        "p, n",
        "    analog begin : y\n        parameter real g = 5.0;\n        I(p, n) <+ 0.0 * V(p, n);\n    end",
    );
    let (inst, g) = ("\\x\u{2}y ", "\\x\u{2}y__g ");
    cases.push(Case::new(
        "a_name_of_an_instance_as_two_names",
        format!("{blk}{with_g}"),
        &format!("    blk x(a, b);\n    leaf {inst}(a, b);\n    analog I(a, b) <+ {inst}.g * V(a, b);"),
        &format!(
            "    analog begin : x__y\n        parameter real g = 5.0;\n        I(a, b) <+ 0.0 * V(a, b);\n    end\n    parameter \
             real {g} = 9.0;\n    analog I(a, b) <+ {g} * V(a, b);\n    analog I(a, b) <+ {g} * V(a, b);"
        ),
        Some(18.0),
    ));
    // a comment that has the whole of what stood for the path `x1.keep` in the text, and
    // a variable of a block whose name has it, beside the variable `qx1__keep` of the
    // module: 9 S of the leaf and 400 S of that variable
    let kept_leaf = module("leaf", "p, n", &items(&kept("#keep = 9.0;"), None));
    let whole = "\u{1}\u{3}x1\u{2}keep\u{1}";
    let above = |name: &str| {
        format!(
            "    real qx1__keep;\n    analog begin\n        qx1__keep = 400.0; // {whole}\n        begin : tb\n            real \
             {name};\n            {name} = 1.0;\n            I(a, b) <+ qx1__keep * V(a, b);\n        end\n    end"
        )
    };
    cases.push(Case::new(
        "a_name_that_has_the_whole_of_a_path",
        kept_leaf,
        &format!("    leaf x1(a, b);\n{}", above(&format!("\\q{whole} "))),
        &format!(
            "{}\n{}",
            items(&kept("#keep = 9.0;"), Some(("twin", "x1__", ["a", "b", ""]))),
            above("other")
        ),
        Some(409.0),
    ));

    // two strings of the block that hides the port, around the statement (the compiler
    // ended with a panic here)
    let strings = kept(&nested(
        "real k;\nk = 9.0;",
        "real c;\nc = 4.0;\n$strobe(\"a %g\u{4} b\", c);",
        "k + 100.0 * c;\n        $strobe(\"c \u{4}\")",
    ));
    cases.push(case(
        "strings_in_the_hiding_block",
        "p, n, c",
        &strings,
        "",
        x1,
        &by_hand(&strings),
        409.0,
    ));

    let mut found = Found::default();
    check("no_marks", &cases, &mut found)?;
    found.conclude()
}

/// A name that the compiler makes for a name of an inner scope of an instance is the name
/// of nothing else: it ends with a piece that no identifier of the file has, so it is no
/// name of the file and no name that an item of an instance gets, and no text is refused
/// for it. Before, the name was the name of the instance and the name of the scope
/// (`x1__a`), and a file with an item of that name was refused at the instantiation.
///
/// An item of that name in the module above (a variable in front of the instance and
/// behind it, a parameter, an alias parameter, a net, a branch, a function, a block, a
/// variable of a block, an instance, the text of a macro), a module of that name, a
/// variable of the block beside and of a function of the instantiated module, a net and a
/// variable of the module between, the net of a port that is left open, a bus of the
/// module above, an array of instances, 64 instances, the module that is flattened
/// itself, a port that is a net of the instance, and an item with the name that the
/// compiler makes now.
pub fn made_names() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let x1 = "    leaf x1(a, b);";
    // 7 S of the variable `a` of the block `lb`, which reads the port at the net `a`, and
    // 30 S; by hand the variable has a name of its own
    let variable = "    analog begin\n        begin : #lb\n            real #a;\n            #a = 7.0;\n            I(@p, @n) <+ #a * \
                    V(@p, @n);\n        end\n        I(@p, @n) <+ 30.0 * V(@p, @n);\n    end";
    let by_hand = |template: &str, prefix: &str| {
        items(template, Some(("twin", prefix, ["a", "b", ""])))
            .replace(&format!("{prefix}a;"), &format!("{prefix}a_of_lb;"))
            .replace(&format!("{prefix}a "), &format!("{prefix}a_of_lb "))
    };
    let leaf = module("leaf", "p, n", &items(variable, None));
    let hand = by_hand(variable, "x1__");
    let one = "    analog begin\n        N = 1.0;\n        I(a, b) <+ N * V(a, b);\n    end";
    // 1 S of an item of the module above: (the case, what stands in front of the modules,
    // the items in front of the instance, the items behind it)
    let above: Vec<(&str, &str, String, String)> = vec![
        ("variable_above", "", "    real x1__a;".to_owned(), one.replace('N', "x1__a")),
        (
            "variable_above_behind_the_instance",
            "",
            String::new(),
            format!("    real x1__a;\n{}", one.replace('N', "x1__a")),
        ),
        (
            "parameter_above",
            "",
            "    parameter real x1__a = 1.0;".to_owned(),
            "    analog I(a, b) <+ x1__a * V(a, b);".to_owned(),
        ),
        (
            "alias_parameter_above",
            "",
            "    parameter real tg = 1.0;\n    aliasparam x1__a = tg;".to_owned(),
            "    analog I(a, b) <+ tg * V(a, b);".to_owned(),
        ),
        (
            "branch_above",
            "",
            "    branch (a, b) x1__a;".to_owned(),
            "    analog I(x1__a) <+ 1.0 * V(x1__a);".to_owned(),
        ),
        (
            "function_above",
            "",
            "    analog function real x1__a;\n        input x;\n        real x;\n        x1__a = x;\n    endfunction".to_owned(),
            "    analog I(a, b) <+ x1__a(1.0) * V(a, b);".to_owned(),
        ),
        (
            "block_above",
            "",
            String::new(),
            "    analog begin : x1__a\n        real z;\n        z = 1.0;\n        I(a, b) <+ z * V(a, b);\n    end".to_owned(),
        ),
        (
            "variable_of_a_block_above",
            "",
            String::new(),
            "    analog begin : tb\n        real x1__a;\n        x1__a = 1.0;\n        I(a, b) <+ x1__a * V(a, b);\n    end".to_owned(),
        ),
        // one more node: as the twin, without the number
        (
            "net_above",
            "",
            "    electrical x1__a;".to_owned(),
            "    analog I(a, x1__a) <+ 1.0 * V(a, x1__a);".to_owned(),
        ),
        ("name_from_a_macro", "`define NM x1__a\n", "    real `NM;".to_owned(), one.replace('N', "`NM")),
        ("the_name_that_is_made_now", "", "    real x1__a__h0;".to_owned(), one.replace('N', "x1__a__h0")),
    ];
    let mut cases: Vec<Case> = above
        .iter()
        .map(|(name, head, front, behind)| {
            Case::new(
                name,
                format!("{head}{leaf}"),
                &format!("{front}\n{x1}\n{behind}"),
                &format!("{front}\n{hand}\n{behind}"),
                Some(38.0),
            )
        })
        .collect();
    let plain = |name: &str| module(name, "p, n", "    analog I(p, n) <+ 1.0 * V(p, n);");
    let by_one = format!("{hand}\n    analog I(a, b) <+ 1.0 * V(a, b);");
    cases.push(Case::new(
        "instance_above",
        format!("{leaf}{}", plain("one")),
        &format!("{x1}\n    one x1__a(a, b);"),
        &by_one,
        Some(38.0),
    ));
    cases.push(Case::new(
        "module_of_that_name",
        format!("{leaf}{}", plain("x1__a")),
        &format!("{x1}\n    x1__a z(a, b);"),
        &by_one,
        Some(38.0),
    ));

    // the block beside has a variable of that name, which is 30 S; and it has one whose
    // 50 S the module adds, beside the block that reads the port (9 S, and 350 S)
    let two_blocks = |other: &str| {
        format!(
            "    real #keep;\n    analog begin\n        begin : #lb\n            real #a;\n            #a = 7.0;\n            I(@p, @n) \
             <+ #a * V(@p, @n);\n        end\n        begin : #lc\n            real {other};\n            {other} = 30.0;\n            \
             #keep = {other};\n        end\n        I(@p, @n) <+ #keep * V(@p, @n);\n    end"
        )
    };
    cases.push(case(
        "variable_of_the_block_beside",
        "p, n",
        &two_blocks("x1__a"),
        "",
        x1,
        &by_hand(&two_blocks("of_lc"), "x1__"),
        37.0,
    ));
    let read_beside = |first: &str, second: &str| {
        format!(
            "    real #t;\n    analog begin\n        begin : #lb\n            real {first};\n            {first} = 5.0;\n            #t = \
             {first};\n        end\n        begin : #lc\n            real {second};\n            {second} = 9.0;\n            I(@p, @n) \
             <+ {second} * V(@p, @n);\n        end\n        I(@p, @n) <+ (350.0 + 10.0 * #t) * V(@p, @n);\n    end"
        )
    };
    cases.push(case(
        "variable_of_the_block_in_front",
        "p, n",
        &read_beside("x1__a", "a"),
        "",
        x1,
        &items(&read_beside("of_lb", "of_lc"), Some(("twin", "x1__", ["a", "b", ""]))),
        409.0,
    ));
    // a function with a variable `top` beside a path with the name of its module (2 S of
    // the parameter, 700 S), and a variable with the name that `top` got
    let function = "    parameter real #g = 2.0;\n    analog function real #f;\n        input x;\n        real x, top, x1__top;\n        \
                    begin\n            top = 7.0;\n            x1__top = 0.0;\n            #f = (@m.#g + 100.0 * top + x1__top) * \
                    x;\n        end\n    endfunction\n    analog I(@p, @n) <+ #f(1.0) * V(@p, @n);";
    cases.push(case(
        "variable_of_the_function",
        "p, n",
        function,
        "",
        x1,
        &items(function, Some(("twin", "x1__", ["a", "b", ""]))),
        702.0,
    ));
    // the module between has a net with the name (one more node: as the twin), and a
    // variable with it (1 S)
    let net_between = module(
        "mid",
        "p, n",
        "    electrical y__a;\n    leaf y(p, n);\n    analog I(y__a, n) <+ V(y__a, n);",
    );
    cases.push(Case::new(
        "net_of_the_module_between",
        format!("{leaf}{net_between}"),
        "    mid x1(a, b);",
        &format!(
            "    electrical x1__y__a;\n{}\n    analog I(x1__y__a, b) <+ V(x1__y__a, b);",
            by_hand(variable, "x1__y__")
        ),
        Some(37.0),
    ));
    let variable_between = module(
        "mid",
        "p, n",
        &format!(
            "    real y__a;\n    leaf y(p, n);\n{}",
            one.replace('N', "y__a").replace("a, b", "p, n")
        ),
    );
    cases.push(Case::new(
        "variable_of_the_module_between",
        format!("{leaf}{variable_between}"),
        "    mid x1(a, b);",
        &format!(
            "    real x1__y__a;\n{}\n{}",
            by_hand(variable, "x1__y__"),
            one.replace('N', "x1__y__a")
        ),
        Some(38.0),
    ));
    // the block variable `open__c` at the net `open__c`, and the port `c` left open: its
    // net is `x1__open__c`
    let open = |name: &str| variable.replace("#a", name);
    let mut open_net = case(
        "net_of_an_open_port",
        "p, n, c",
        &open("open__c"),
        "",
        "    leaf x1(a, open__c);",
        &format!(
            "    electrical x1__open__c;\n{}",
            items(&open("of_lb"), Some(("twin", "x1__", ["a", "open__c", ""])))
        ),
        37.0,
    );
    open_net.ports = "a, open__c";
    cases.push(open_net);
    // a block variable whose name ends as the name of a bus of the module above does: 9 S,
    // 27 S, and 1 S of the variable above
    let ends_as_a_bus = |name: &str| {
        kept(&format!(
            "begin : #lb\n    real {name};\n    {name} = 9.0;\n    #keep = {name} + 27.0;\nend"
        ))
    };
    let bus = "    electrical [0:1] w;\n    real x1__x__w;";
    let of_above = one.replace('N', "x1__x__w");
    cases.push(case(
        "name_that_ends_as_a_bus_above",
        "p, n",
        &ends_as_a_bus("x__w"),
        "",
        &format!("{bus}\n{x1}\n{of_above}"),
        &format!(
            "{bus}\n{}\n{of_above}",
            items(&ends_as_a_bus("of_lb"), Some(("twin", "x1__", ["a", "b", ""])))
        ),
        37.0,
    ));
    // an array of instances, and 64 instances, with variables above
    cases.push(Case::new(
        "array_of_instances",
        leaf.clone(),
        &format!("    real x_0__a;\n    leaf x[0:1](a, b);\n{}", one.replace('N', "x_0__a")),
        &format!(
            "    real x_0__a;\n{}\n{}\n{}",
            by_hand(variable, "x_0__"),
            by_hand(variable, "x_1__"),
            one.replace('N', "x_0__a")
        ),
        Some(75.0),
    ));
    let insts: Vec<String> = (1..=64).map(|k| format!("    leaf x{k}(a, b);")).collect();
    let twins: Vec<String> = (1..=64).map(|k| by_hand(variable, &format!("x{k}__"))).collect();
    let two = "    real x1__a, x64__a;";
    let of_two = "    analog begin\n        x1__a = 1.0;\n        x64__a = 1.0;\n        I(a, b) <+ (x1__a + x64__a) * V(a, b);\n    end";
    cases.push(Case::new(
        "instances_64",
        leaf.clone(),
        &format!("{two}\n{}\n{of_two}", insts.join("\n")),
        &format!("{two}\n{}\n{of_two}", twins.join("\n")),
        Some(64.0 * 37.0 + 2.0),
    ));
    // The module that is flattened itself: its block has a variable `a` beside a path to
    // the port of its instance, which is the net `a`; 2 S of the leaf, 30 S of the block,
    // 3 S of its variable and 1 S of a variable `a_` of the module
    let itself = |y: &str, a: &str, at: &str| {
        format!(
            "    real keep, a_;\n{y}\n    analog begin\n        a_ = 1.0;\n        begin : mb\n            real {a};\n            {a} = \
             3.0;\n            keep = {a};\n            I({at}, b) <+ 30.0 * V({at}, b);\n        end\n        I(a, b) <+ (keep + a_) * \
             V(a, b);\n    end"
        )
    };
    cases.push(Case::new(
        "module_that_is_flattened",
        module("leaf", "p, n", "    analog I(p, n) <+ 2.0 * V(p, n);"),
        &itself("    leaf y(a, b);", "a", "y.p"),
        &itself("    analog I(a, b) <+ 2.0 * V(a, b);", "of_mb", "a"),
        Some(36.0),
    ));
    // The port `p` is hidden by a variable of the block and is at the net `n`; the port
    // `n` is at the net `p`, so the variable is written with a new name: 7 S of it and
    // 30 S. With the flow into `p` read, that port is a net of the instance (`x1__p`): as
    // the twin.
    let crossed = |flow: &str| {
        format!(
            "    analog begin\n        begin : #lb\n            real p;\n            p = 7.0;\n            I(@m.@p, @n) <+ p * \
             V(@m.@p, @n);\n        end\n        I(@p, @n) <+ 30.0 * V(@p, @n){flow};\n    end"
        )
    };
    let crossed_by_hand = |net: &str, flow: &str| {
        format!(
            "    analog begin\n        begin : x1__lb\n            real of_lb;\n            of_lb = 7.0;\n            I({net}, p) <+ of_lb \
             * V({net}, p);\n        end\n        I({net}, p) <+ 30.0 * V({net}, p){flow};\n    end"
        )
    };
    let mut hidden_and_renamed = case(
        "one_word_hidden_and_renamed",
        "p, n",
        &crossed(""),
        "",
        "    leaf x1(n, p);",
        &crossed_by_hand("n", ""),
        37.0,
    );
    hidden_and_renamed.ports = "n, p";
    cases.push(hidden_and_renamed);
    let mut own_net = case(
        "port_that_is_a_net_of_the_instance",
        "p, n",
        &crossed(" + 0.0 * I(<@p>)"),
        "",
        "    leaf x1(n, p);",
        &format!(
            "    electrical x1__p;\n    branch (n, x1__p) x1__flow__p;\n    analog V(x1__flow__p) <+ 0;\n{}",
            crossed_by_hand("x1__p", " + 0.0 * I(x1__flow__p)")
        ),
        37.0,
    );
    own_net.ports = "n, p";
    cases.push(own_net);

    let mut found = Found::default();
    check("made_names", &cases, &mut found)?;
    found.conclude()
}

/// `$param_given` of an alias parameter in an instantiated module is `$param_given` of the
/// parameter that it names: 1 where the instantiation assigns that parameter, by its own
/// name, by the alias or by order. Before, it was 0 there (404 S where the text says
/// 414 S). And a value that the instantiation assigns to a parameter is its value also
/// where the default value in the module is such a function (102 S for 502 S before).
///
/// Given by the alias, by the name, by order and not at all; with two levels, three
/// instances and an array of instances; in a block that hides a port; under a parameter
/// of a block that hides the parameter (the alias is that of the module), and under a
/// parameter of a block that hides the alias.
pub fn alias_given() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // the leaf with the statements `block` that set `keep`: `keep` and the parameter
    let leaf = |block: &str| {
        format!(
            "    parameter real #g = 2.0;\n    aliasparam #ga = #g;\n    real #keep;\n    analog begin\n{}\n        I(@p, @n) <+ \
             (#keep + #g) * V(@p, @n);\n    end",
            indent(&[block], "        ")
        )
    };
    let plain = leaf("#keep = 400.0 + 10.0 * $param_given(#ga);");
    // by hand: the default value is the one that is assigned, and the function is 1
    let by_hand = |template: &str, prefix: &str, g: &str| {
        let given = !g.is_empty();
        items(template, Some(("twin", prefix, ["a", "b", ""])))
            .replacen(
                &format!("{prefix}g = 2.0"),
                &format!("{prefix}g = {}", if given { g } else { "2.0" }),
                1,
            )
            .replace(
                &format!("$param_given({prefix}ga)"),
                if given { "1" } else { "$param_given(GA)" },
            )
            .replace("GA", &format!("{prefix}ga"))
    };
    let hides_port = leaf("begin : #lb\n    real n;\n    n = 3.0;\n    #keep = 400.0 + n + 10.0 * $param_given(#ga);\nend");
    let hides_parameter = leaf(
        "begin : #lb\n    parameter real #g = 5.0;\n    #keep = 400.0 + 10.0 * $param_given(#ga) + 100.0 * $param_given(#g) + \
         #g;\nend",
    );
    let hides_alias =
        leaf("begin : #lb\n    parameter real #ga = 5.0;\n    #keep = 400.0 + 10.0 * $param_given(#ga) + #ga;\nend");
    // (the case, the items of the leaf, the instantiation, the items by hand, the value)
    let x1 = |given: &str| format!("    leaf {given}x1(a, b);");
    let one: Vec<(&str, &String, String, String, f64)> = vec![
        ("by_the_alias", &plain, x1("#(.ga(4.0)) "), by_hand(&plain, "x1__", "4.0"), 414.0),
        ("by_the_name", &plain, x1("#(.g(4.0)) "), by_hand(&plain, "x1__", "4.0"), 414.0),
        ("by_order", &plain, x1("#(4.0) "), by_hand(&plain, "x1__", "4.0"), 414.0),
        ("not_given", &plain, x1(""), by_hand(&plain, "x1__", ""), 402.0),
        (
            "in_a_block_that_hides_a_port",
            &hides_port,
            x1("#(.ga(4.0)) "),
            by_hand(&hides_port, "x1__", "4.0"),
            417.0,
        ),
        // the parameter of the block is not given: `$param_given` of it stays by hand
        (
            "alias_of_a_parameter_that_a_block_hides",
            &hides_parameter,
            x1("#(.ga(4.0)) "),
            by_hand(&hides_parameter, "x1__", "4.0"),
            419.0,
        ),
        (
            "alias_of_a_parameter_that_a_block_hides_by_the_name",
            &hides_parameter,
            x1("#(.g(4.0)) "),
            by_hand(&hides_parameter, "x1__", "4.0"),
            419.0,
        ),
        (
            "alias_of_a_parameter_that_a_block_hides_not_given",
            &hides_parameter,
            x1(""),
            by_hand(&hides_parameter, "x1__", ""),
            407.0,
        ),
        // the parameter of the block has the name of the alias: the function is that of
        // the parameter of the block, by hand too
        (
            "parameter_of_a_block_that_hides_the_alias",
            &hides_alias,
            x1("#(.ga(4.0)) "),
            items(&hides_alias, Some(("twin", "x1__", ["a", "b", ""]))).replacen(
                "x1__g = 2.0",
                "x1__g = 4.0",
                1,
            ),
            409.0,
        ),
        (
            "parameter_of_a_block_that_hides_the_alias_by_the_name",
            &hides_alias,
            x1("#(.g(4.0)) "),
            items(&hides_alias, Some(("twin", "x1__", ["a", "b", ""]))).replacen(
                "x1__g = 2.0",
                "x1__g = 4.0",
                1,
            ),
            409.0,
        ),
        (
            "three_instances",
            &plain,
            "    leaf #(.ga(4.0)) x1(a, b);\n    leaf #(.g(5.0)) x2(a, b);\n    leaf x3(a, b);"
                .to_owned(),
            format!(
                "{}\n{}\n{}",
                by_hand(&plain, "x1__", "4.0"),
                by_hand(&plain, "x2__", "5.0"),
                by_hand(&plain, "x3__", "")
            ),
            414.0 + 415.0 + 402.0,
        ),
        (
            "array_of_instances",
            &plain,
            "    leaf #(.ga(4.0)) x[0:1](a, b);".to_owned(),
            format!("{}\n{}", by_hand(&plain, "x_0__", "4.0"), by_hand(&plain, "x_1__", "4.0")),
            828.0,
        ),
    ];
    let mut cases: Vec<Case> = one
        .iter()
        .map(|(name, template, inst, twin, g)| case(name, "p, n", template, "", inst, twin, *g))
        .collect();
    // The hiding block under the parameter: the function of the parameter of the block
    // is 0 with nothing given, and by hand it is the function of that parameter, whose
    // name the block has. (The block is `x1__lb`, its parameter `x1__g` in it.)

    // Two levels: the module between assigns the alias of the leaf the value of its own
    // parameter, and reads `$param_given` of its own alias (1000 S).
    let between = |given: &str| {
        module(
            "mid",
            "p, n",
            &format!(
                "    parameter real mg = 3.0;\n    aliasparam mga = mg;\n    leaf #({given}) y(p, n);\n    analog I(p, n) <+ 1000.0 * \
                 $param_given(mga) * V(p, n);"
            ),
        )
    };
    let between_by_hand = |mg: &str, given: &str, g: &str| {
        format!(
            "    parameter real x1__mg = {mg};\n    aliasparam x1__mga = x1__mg;\n{}\n    analog I(a, b) <+ 1000.0 * {given} * V(a, b);",
            by_hand(&plain, "x1__y__", g)
        )
    };
    let two: Vec<(&str, &str, &str, String, f64)> = vec![
        (
            "two_levels_by_the_alias",
            ".ga(mg)",
            "    mid #(.mga(5.0)) x1(a, b);",
            between_by_hand("5.0", "1", "x1__mg"),
            1415.0,
        ),
        (
            "two_levels_by_the_name",
            ".ga(mg)",
            "    mid #(.mg(5.0)) x1(a, b);",
            between_by_hand("5.0", "1", "x1__mg"),
            1415.0,
        ),
        (
            "two_levels_not_given_above",
            ".ga(mg)",
            "    mid x1(a, b);",
            between_by_hand("3.0", "$param_given(x1__mga)", "x1__mg"),
            413.0,
        ),
        (
            "two_levels_a_number_between",
            ".g(6.0)",
            "    mid x1(a, b);",
            between_by_hand("3.0", "$param_given(x1__mga)", "6.0"),
            416.0,
        ),
    ];
    for (name, given, inst, twin, g) in &two {
        cases.push(case(name, "p, n", &plain, &between(given), inst, twin, *g));
    }

    // the default value of a parameter is the function, and the instantiation assigns the
    // parameter: 100 S for each of its 5, and 2 S; not assigned, it is the function (1)
    let default = "    parameter real #g = 1.0;\n    parameter integer #q = $param_given(#g);\n    analog I(@p, @n) <+ (100.0 * #q + \
                   #g) * V(@p, @n);";
    let default_by_hand = |q: &str| {
        items(default, Some(("twin", "x1__", ["a", "b", ""])))
            .replacen("x1__g = 1.0", "x1__g = 2.0", 1)
            .replace("$param_given(x1__g)", q)
    };
    cases.push(case(
        "default_value_is_the_function_and_is_assigned",
        "p, n",
        default,
        "",
        "    leaf #(.g(2.0), .q(5)) x1(a, b);",
        &default_by_hand("5"),
        502.0,
    ));
    cases.push(case(
        "default_value_is_the_function",
        "p, n",
        default,
        "",
        "    leaf #(.g(2.0)) x1(a, b);",
        &default_by_hand("1"),
        102.0,
    ));

    let mut found = Found::default();
    check("alias_given", &cases, &mut found)?;
    found.conclude()
}

/// What the tests of the names that hide a port and of the names that are written with a
/// new name did not have: `$port_connected`, the flow into a port and the branch of a port
/// beside the scope that hides the port (and inside of it, which is the error of the
/// module by itself, at its place in the file); the hiding name made by macros, by an
/// include file, as an escaped name, with an attribute, beside a string, and with the
/// ports connected by name; the hiding block under `while`, `for` and in `analog initial`;
/// and one word that hides a port and is spelled like the net at another one.
pub fn hidden_ports_more() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let x1 = "    leaf x1(a, b);";
    let by_hand = |template: &str| items(template, Some(("twin", "x1__", ["a", "b", "b"])));
    // 7 S of a name that is spelled like the net above and 30 S of the one that hides the
    // port `p`; and 7 S of a variable `a` of a block that reads the port at the net `a`
    let both = "a + 10.0 * p";
    let around = kept(&nested("real a;\na = 7.0;", "real p;\np = 3.0;", both));
    let reads = "I(@p, @n) <+ #a * V(@p, @n);";
    let variable = format!(
        "    analog begin\n        begin : #lb\n            real #a;\n            #a = 7.0;\n            {reads}\n        end\n        \
         I(@p, @n) <+ 30.0 * V(@p, @n);\n    end"
    );
    let lb = |inner: &str| {
        format!(
            "begin : #lb\n    real a;\n    integer j;\n    a = 7.0;\n{}\nend",
            indent(&[inner], "    ")
        )
    };
    let mut cases: Vec<Case> = Vec::new();
    // (the case, the ports of the leaf, its items, the instantiation, the items by hand)
    let hidden: Vec<(&str, &str, String, &str, String)> = vec![
        (
            "under_while",
            "p, n",
            kept(&lb("j = 0;\nwhile (j < 1) begin : wl\n    real p;\n    p = 3.0;\n    #keep = a + 10.0 * p;\n    j = j + 1;\nend")),
            x1,
            String::new(),
        ),
        (
            "under_for",
            "p, n",
            kept(&lb("for (j = 0; j < 1; j = j + 1) begin : fl\n    real p;\n    p = 3.0;\n    #keep = a + 10.0 * p;\nend")),
            x1,
            String::new(),
        ),
        (
            "in_analog_initial",
            "p, n",
            "    real #keep;\n    analog initial begin : #ib\n        real p;\n        p = 3.0;\n        #keep = 7.0 + 10.0 * p;\n    \
             end\n    analog I(@p, @n) <+ #keep * V(@p, @n);"
                .to_owned(),
            x1,
            String::new(),
        ),
        (
            "escaped_name_that_hides",
            "p, n",
            kept(&nested("real a;\na = 7.0;", "real \\p ;\n\\p  = 3.0;", "a + 10.0 * \\p ")),
            x1,
            String::new(),
        ),
        ("escaped_name_of_the_port", "\\p , n", around.clone(), x1, String::new()),
        (
            "escaped_name_that_is_renamed",
            "p, n",
            variable.replace("#a", "\\a "),
            x1,
            by_hand(&variable),
        ),
        (
            "attribute_at_the_name_that_hides",
            "p, n",
            kept(&nested("real a;\na = 7.0;", "(* desc = \"p a x1__a\" *) real p;\np = 3.0;", both)),
            x1,
            String::new(),
        ),
        (
            "attribute_at_the_name_that_is_renamed",
            "p, n",
            variable.replace("real #a;", "(* desc = \"kept\", units = \"a\" *) real #a;"),
            x1,
            String::new(),
        ),
        (
            "string_beside_the_name_that_hides",
            "p, n",
            kept(&nested("real a;\na = 7.0;", "real p;\np = 3.0;\n$strobe(\"p a x1__a %g\", p);", both)),
            x1,
            String::new(),
        ),
        ("by_name", "p, n", around.clone(), "    leaf x1(.n(b), .p(a));", String::new()),
        ("by_name_renamed", "p, n", variable.clone(), "    leaf x1(.n(b), .p(a));", String::new()),
        (
            "by_name_left_open",
            "p, n, c",
            kept(&nested("real a;\na = 7.0;", "real c;\nc = 3.0;", "a + 10.0 * c")),
            "    leaf x1(.c(), .n(b), .p(a));",
            format!(
                "    electrical x1__open__c;\n{}",
                by_hand(&kept(&nested("real a;\na = 7.0;", "real c;\nc = 3.0;", "a + 10.0 * c")))
            ),
        ),
    ];
    for (name, ports, template, inst, twin) in &hidden {
        let twin = if twin.is_empty() { by_hand(template) } else { twin.clone() };
        cases.push(case(name, ports, template, "", inst, &twin, 37.0));
    }
    // a parameter that is a string, compared with the name of the port in the hiding block
    let string = format!(
        "    parameter string #s = \"zz\";\n{}",
        kept(&nested(
            "real a;\na = 7.0;",
            "real p;\np = 3.0;",
            "a + ((#s == \"p\") ? 10.0 : 20.0) * p"
        ))
    );
    cases.push(case(
        "string_that_is_the_name_of_the_port",
        "p, n",
        &string,
        "",
        "    leaf #(.s(\"p\")) x1(a, b);",
        &by_hand(&string).replacen("x1__s = \"zz\"", "x1__s = \"p\"", 1),
        37.0,
    ));
    // macros make the declaration that hides, its name and the expression; and the name
    // that is renamed and what reads the port
    let macros = "`define HIDE real p;\n`define NM p\n`define USE(x) (a + 10.0 * x)\n`define VAR a\n`define RD V(p, n)\n";
    let by_macros = kept(&nested("real a;\na = 7.0;", "`HIDE\n`NM = 3.0;", "`USE(`NM)"));
    cases.push(Case::new(
        "macros_make_the_name_that_hides",
        format!("{macros}{}", module("leaf", "p, n", &items(&by_macros, None))),
        x1,
        &by_hand(&by_macros),
        Some(37.0),
    ));
    let renamed_by_macros = "    analog begin\n        begin : lb\n            real `VAR;\n            `VAR = 7.0;\n            I(p, n) <+ \
                             `VAR * `RD;\n        end\n        I(p, n) <+ 30.0 * V(p, n);\n    end";
    cases.push(Case::new(
        "macros_make_the_name_that_is_renamed",
        format!("{macros}{}", module("leaf", "p, n", renamed_by_macros)),
        x1,
        &by_hand(&variable),
        Some(37.0),
    ));
    // the hiding block is in an include file
    let file = "openvaf_instance_arrays_hidden_ports_more_block.inc";
    std::fs::write(
        std::env::temp_dir().join(file),
        items(&nested("real a;\na = 7.0;", "real p;\np = 3.0;", both), None),
    )?;
    let included = format!("    real keep;\n    analog begin\n`include \"{file}\"\n        I(p, n) <+ keep * V(p, n);\n    end");
    cases.push(Case::new(
        "include_file_has_the_block_that_hides",
        module("leaf", "p, n", &included),
        x1,
        &by_hand(&around),
        Some(37.0),
    ));

    // `$port_connected(c)` (1000 S), the flow into `c` and the branch of `c` beside the
    // block that hides `c` (4, 400 S); the port `c` is at the net `b`, or left open
    let beside = |reads: &str| {
        format!(
            "    real #keep, #t;\n    analog begin\n        begin : #lb\n            real c;\n            c = 4.0;\n            #t = \
             c;\n        end\n        begin : #lc\n            #keep = 9.0 + 100.0 * #t + {reads};\n        end\n        I(@p, @n) <+ \
             #keep * V(@p, @n);\n    end"
        )
    };
    let connected = beside("1000.0 * $port_connected(@c)");
    cases.push(case(
        "port_connected_beside",
        "p, n, c",
        &connected,
        "",
        "    leaf x1(a, b, b);",
        &by_hand(&connected).replace("$port_connected(b)", "1"),
        1409.0,
    ));
    cases.push(case(
        "port_connected_beside_left_open",
        "p, n, c",
        &connected,
        "",
        x1,
        &format!(
            "    electrical x1__open__c;\n{}",
            by_hand(&connected).replace("$port_connected(b)", "0")
        ),
        409.0,
    ));
    // the port is a net of the instance behind a branch whose flow is the flow into it:
    // as the twin, which has that net and that branch by hand
    let tie = "    electrical x1__c;\n    branch (b, x1__c) x1__flow__c;\n    analog V(x1__flow__c) <+ 0;\n";
    let at_own_net = |template: &str| items(template, Some(("twin", "x1__", ["a", "b", "x1__c"])));
    let flow = format!("{}\n    analog I(@c, @n) <+ 0.5 * V(@c, @n);", beside("I(<@c>)"));
    cases.push(case(
        "flow_beside",
        "p, n, c",
        &flow,
        "",
        "    leaf x1(a, b, b);",
        &format!("{tie}{}", at_own_net(&flow).replace("I(<x1__c>)", "I(x1__flow__c)")),
        409.0,
    ));
    let branch = format!(
        "    branch (<@c>) #pb;\n{}\n    analog I(@c, @n) <+ 0.5 * V(@c, @n);",
        beside("I(#pb)")
    );
    cases.push(case(
        "port_branch_beside",
        "p, n, c",
        &branch,
        "",
        "    leaf x1(a, b, b);",
        &format!(
            "{tie}{}",
            at_own_net(&branch)
                .replace("    branch (<x1__c>) x1__pb;\n", "")
                .replace("I(x1__pb)", "I(x1__flow__c)")
        ),
        409.0,
    ));
    // one word: the block hides the port `n` and reads the port `p`, which is at the net
    // `n` of the module above; and the block around reads the port `n`, which is at a net
    // of that name, where the block inside hides it
    let one_word = "    analog begin\n        begin : #lb\n            real n;\n            n = 7.0;\n            I(@p, @m.@n) <+ n * \
                    V(@p, @m.@n);\n        end\n        I(@p, @n) <+ 30.0 * V(@p, @n);\n    end";
    let mut crossed = case(
        "one_word_hides_a_port_and_is_the_net_at_another",
        "p, n",
        one_word,
        "",
        "    leaf x1(n, p);",
        "    analog begin\n        begin : x1__lb\n            real of_lb;\n            of_lb = 7.0;\n            I(n, p) <+ of_lb * V(n, \
         p);\n        end\n        I(n, p) <+ 30.0 * V(n, p);\n    end",
        37.0,
    );
    crossed.ports = "n, p";
    cases.push(crossed);
    let same = kept(&nested("I(@p, @n) <+ 30.0 * V(@p, @n);", "real n;\nn = 7.0;", "n"));
    let mut straight = case(
        "port_at_a_net_of_its_name",
        "p, n",
        &same,
        "",
        "    leaf x1(p, n);",
        &items(&same, Some(("twin", "x1__", ["p", "n", ""]))),
        37.0,
    );
    straight.ports = "p, n";
    cases.push(straight);

    let mut found = Found::default();
    check("hidden_ports_more", &cases, &mut found)?;

    // inside the block that hides the port the function and the flow ask for a port and
    // find a variable: the error of the module by itself, at its place in the file
    let inside = |reads: &str| {
        format!(
            "`include \"disciplines.vams\"\n{}{}",
            module(
                "leaf",
                "p, n, c",
                &format!(
                    "    real keep;\n    analog begin\n        begin : lb\n            real c;\n            c = 4.0;\n            keep = \
                     9.0 + 100.0 * c + {reads};\n        end\n        I(p, n) <+ keep * V(p, n);\n    end"
                )
            ),
            module("top", "a, b", "    leaf x1(a, b, b);")
        )
    };
    let errors: Vec<Wrong> = vec![
        (
            "port_connected_inside".to_owned(),
            inside("1000.0 * $port_connected(c)"),
            vec![(
                "type mismatch: expected net reference but found real variable reference"
                    .to_owned(),
                10,
                63,
            )],
        ),
        (
            "flow_inside".to_owned(),
            inside("I(<c>)"),
            vec![("expected node but found variable 'c'".to_owned(), 10, 40)],
        ),
    ];
    check_errors("hidden_ports_more", &errors, &mut found)?;
    found.conclude()
}

/// The block `lb` of a module with three ports. It declares `c` (the third port of the
/// module), `b` (the net of the module above at that port) and `g` (a parameter of the
/// module that has the instance), with the values `of`; it sets `keep` to `keep` behind
/// its items `inside`, and with `reads` it reads two ports by the name of the module (its
/// name `b` is then written with a new name).
fn hiding_block(of: [&str; 3], keep: &str, reads: bool, inside: &str) -> String {
    let reads = if reads { "            I(@m.@p, @m.@c) <+ 0.0 * V(@m.@p, @m.@c);\n" } else { "" };
    format!(
        "        begin : #lb\n            parameter real c = {};\n            parameter real b = {};\n            parameter \
         real g = {};\n{inside}{reads}            #keep = {keep};\n        end\n",
        of[0], of[1], of[2]
    )
}

/// The items of the leaf of the tests below: `r` S between `p` and `n`, and a block `lb`
/// that declares 20, 30 and 40
fn hiding_leaf(reads: bool, r: &str) -> String {
    format!(
        "    parameter real #r = {r};\n    real #keep;\n    analog begin\n{}        I(@p, @n) <+ (#keep + #r) * V(@p, @n);\n        \
         I(@c, @n) <+ 0.5 * V(@c, @n);\n    end",
        hiding_block(["20.0", "30.0", "40.0"], "0.0 * (c + b + g)", reads, "")
    )
}

/// The items of the module that has the instance `x1` of that leaf (`<x1>`): a block `lb`
/// that declares 4, 7 and 6 (400 S), the items `place` behind the instance, and `g + q` S
/// with the statement `stmt`
fn hiding_host(reads: bool, place: &str, stmt: &str, inside: &str) -> String {
    let more = if inside.is_empty() { "" } else { " + qq" };
    format!(
        "    parameter real #g = 1.0;\n    real #keep;\n    analog begin\n{}    end\n<x1>\n{place}\n    analog begin\n        I(@p, \
         @n) <+ (#keep + #g + #q) * V(@p, @n);\n{stmt}        I(@c, @n) <+ 0.5 * V(@c, @n);\n    end",
        hiding_block(["4.0", "7.0", "6.0"], &format!("100.0 * c + 0.0 * (b + g){more}"), reads, inside)
    )
}

/// A place of a module where a word can stand: its name, the items of the module, a
/// statement and the items of the block `lb`, each with `{w}` for the word (and `{v}` for
/// its value), and whether the value of the word is in the conductance
type Place = (&'static str, &'static str, &'static str, &'static str, bool);

/// A word: its name, how the module writes it, how the twin writes it by hand, its value,
/// and whether the module above assigns the parameter `g`
type Word = (&'static str, &'static str, &'static str, f64, bool);

/// What has the instance of the module with the word
#[derive(Clone, Copy)]
enum Above {
    /// Nothing: the module is `top` itself, and the third port of the leaf is at `b`
    Itself,
    /// `top` (2), the module `big` in `top` (3), or `big` in the module `huge` in `top` (4)
    Levels(usize),
    /// `top`, as an array of two instances
    Array,
    /// `top`, as so many instances
    Count(usize),
}

/// The word `word` at the place `place` of a module with a block that declares the names
/// of [`hiding_block`] and with an instance of a leaf that has such a block; `reads` says
/// which of the two blocks reads a port. The twin has the items by hand.
fn placed(name: &str, place: &Place, word: &Word, reads: (bool, bool), above: Above) -> Case {
    let &(_, at, stmt, inside, counts) = place;
    let &(_, written, by_hand, value, given) = word;
    let filled = |text: &str, w: &str| text.replace("{w}", w).replace("{v}", &format!("{value:?}"));
    let at = if at.is_empty() { "    localparam real #q = 0.0;" } else { at };
    let leaf = hiding_leaf(reads.1, "0.0");
    let itself = matches!(above, Above::Itself);
    // the items of the module with the word `w`: as it is written, or by hand in the twin
    // with `prefix` in front of its names
    let host = |w: &str, prefix: Option<&str>| {
        let mut text = hiding_host(reads.0, &filled(at, w), &filled(stmt, w), &filled(inside, w));
        if itself {
            text = text.replace("@c", "@n");
        }
        let nets = ["a", "b", "b"];
        match prefix {
            None => {
                let (module, nets) = if itself { ("top", nets) } else { ("mid", ["p", "n", "c"]) };
                let ports = nets.join(", ");
                let w = items(w, Some((module, "", nets)));
                items(&text, Some((module, "", nets)))
                    .replace("<x1>", &format!("    leaf x1({ports});"))
                    .replace("<x2>", &format!("    leaf #(.r({w} + 5.0)) x2({ports});"))
            }
            Some(prefix) => {
                let x1 = items(&leaf, Some(("twin", &format!("{prefix}x1__"), nets)));
                let w = items(w, Some(("twin", prefix, nets)));
                let x2 = hiding_leaf(reads.1, "<w>");
                let x2 = items(&x2, Some(("twin", &format!("{prefix}x2__"), nets)))
                    .replace("<w>", &format!("{w} + 5.0"));
                items(&text, Some(("twin", prefix, nets))).replace("<x1>", &x1).replace("<x2>", &x2)
            }
        }
    };
    let g = 406.0 + if given { 2.0 } else { 0.0 } + if counts { value } else { 0.0 };
    let assigned = |text: String, prefix: &str| match given {
        true => {
            text.replacen(&format!("real {prefix}g = 1.0;"), &format!("real {prefix}g = 3.0;"), 1)
        }
        false => text,
    };
    let leaf = module("leaf", "p, n, c", &items(&leaf, None));
    if itself {
        let (top, twin) =
            (assigned(host(written, None), ""), assigned(host(by_hand, Some("")), ""));
        return Case::new(name, leaf, &top, &twin, Some(g));
    }
    let mut modules = format!("{leaf}{}", module("mid", "p, n, c", &host(written, None)));
    let assign = if given { "#(.g(3.0)) " } else { "" };
    let (top, prefixes): (String, Vec<String>) = match above {
        Above::Levels(3) => {
            modules.push_str(&module("big", "p, n, c", &format!("    mid {assign}m(p, n, c);")));
            ("    big z(a, b, b);".to_owned(), vec!["z__m__".to_owned()])
        }
        Above::Levels(4) => {
            modules.push_str(&module("big", "p, n, c", &format!("    mid {assign}m(p, n, c);")));
            modules.push_str(&module("huge", "p, n, c", "    big z(p, n, c);"));
            ("    huge w(a, b, b);".to_owned(), vec!["w__z__m__".to_owned()])
        }
        Above::Array => (
            format!("    mid {assign}y[0:1](a, b, b);"),
            vec!["y_0__".to_owned(), "y_1__".to_owned()],
        ),
        Above::Count(count) => {
            let insts: Vec<String> =
                (1..=count).map(|k| format!("    mid {assign}y{k}(a, b, b);")).collect();
            (insts.join("\n"), (1..=count).map(|k| format!("y{k}__")).collect())
        }
        _ => (format!("    mid {assign}y(a, b, b);"), vec!["y__".to_owned()]),
    };
    let twin: Vec<String> =
        prefixes.iter().map(|prefix| assigned(host(by_hand, Some(prefix)), prefix)).collect();
    Case::new(name, modules, &top, &twin.join("\n"), Some(g * prefixes.len() as f64))
}

/// The places of a module, see [`Place`]: the default, the range and the pattern of a
/// parameter, a localparam, the value that an instantiation assigns (to the instance
/// `x2`), the first value of a variable, the value of an attribute and a statement
static PLACES: [Place; 8] = [
    ("default", "    parameter real #q = {w} + 5.0;", "", "", true),
    ("range", "    parameter real #q = 5.0 from [{w} - {v} + 4.9:{w} - {v} + 5.1];", "", "", false),
    ("localparam", "    localparam real #q = {w} + 5.0;", "", "", true),
    (
        "array",
        "    parameter real #arr[0:1] = '{{w}, 2.0};\n    localparam real #q = #arr[0] + 5.0;",
        "",
        "",
        true,
    ),
    ("value", "    localparam real #q = 0.0;\n<x2>", "", "", true),
    ("variable", "    real #q = {w} + 5.0;", "", "", true),
    ("attribute", "    (* foo = {w} + 5.0 *) parameter real #q = 5.0;", "", "", false),
    (
        "statement",
        "    parameter real #q = 5.0;",
        "        I(@p, @n) <+ {w} * V(@p, @n);\n",
        "",
        true,
    ),
];

/// The same places in the block `lb` of the module, for a word that the block declares
static PLACES_OF_THE_BLOCK: [Place; 6] = [
    ("default", "", "", "            parameter real qq = {w} + 5.0;\n", true),
    (
        "range",
        "",
        "",
        "            parameter real qq = 5.0 from [{w} - {v} + 4.9:{w} - {v} + 5.1];\n",
        false,
    ),
    ("localparam", "", "", "            localparam real qq = {w} + 5.0;\n", true),
    ("variable", "", "", "            real qq = {w} + 5.0;\n", true),
    ("attribute", "", "", "            (* foo = {w} + 5.0 *) parameter real qq = 5.0;\n", false),
    ("statement", "", "", "            real qq;\n            qq = {w} + 5.0;\n", true),
];

/// The words, see [`Word`]: a path to a name of the block of the module itself that is
/// spelled like its port (also through the name of the module), like the net above, like
/// its parameter that the module above assigns (also in `$param_given`), and a path to
/// the name of that spelling in the block `lb` of the instance `x1`; and the same paths
/// with `$root` and the name of the module in front
static WORDS: [Word; 16] = [
    ("own_port", "lb.c", "#lb.c", 4.0, false),
    ("own_port_by_module", "@m.lb.c", "@m.#lb.c", 4.0, false),
    ("own_net", "lb.b", "#lb.b", 7.0, false),
    ("own_given", "lb.g", "#lb.g", 6.0, true),
    (
        "own_given_function",
        "(lb.g + 100.0 * $param_given(lb.g))",
        "(#lb.g + 100.0 * $param_given(#lb.g))",
        6.0,
        true,
    ),
    ("inst_port", "x1.lb.c", "#x1__lb.c", 20.0, false),
    ("inst_net", "x1.lb.b", "#x1__lb.b", 30.0, false),
    ("inst_given", "x1.lb.g", "#x1__lb.g", 40.0, true),
    ("inst_by_module", "@m.x1.lb.c", "@m.#x1__lb.c", 20.0, false),
    ("root_own_port", "$root.@m.lb.c", "$root.@m.#lb.c", 4.0, false),
    ("root_own_net", "$root.@m.lb.b", "$root.@m.#lb.b", 7.0, false),
    ("root_own_given", "$root.@m.lb.g", "$root.@m.#lb.g", 6.0, true),
    (
        "root_own_given_function",
        "($root.@m.lb.g + 100.0 * $param_given($root.@m.lb.g))",
        "($root.@m.#lb.g + 100.0 * $param_given($root.@m.#lb.g))",
        6.0,
        true,
    ),
    ("root_inst_port", "$root.@m.x1.lb.c", "$root.@m.#x1__lb.c", 20.0, false),
    ("root_inst_net", "$root.@m.x1.lb.b", "$root.@m.#x1__lb.b", 30.0, false),
    ("root_inst_given", "$root.@m.x1.lb.g", "$root.@m.#x1__lb.g", 40.0, true),
];

/// The plain words that the block `lb` declares
static WORDS_OF_THE_BLOCK: [Word; 3] =
    [("port", "c", "c", 4.0, false), ("net", "b", "b", 7.0, false), ("given", "g", "g", 6.0, true)];

/// A name of an inner scope is that name in every text of the module that the compiler
/// writes for an instance, and not only in a statement: in the default, the range and the
/// pattern of a parameter, in a localparam, in the value that an instantiation assigns, in
/// the first value of a variable and in the value of an attribute. Before, a path to a
/// name of a block that is spelled like a port (`lb.c`) was the net above in the
/// declaration of a parameter and in the value of an instantiation (413 S where the text
/// says 410 S), or an error at a line of the text that the compiler makes.
///
/// Rows: a place and a word. A path to a name of the module's own block that is spelled
/// like its port, like the net above, like a parameter that the module above assigns,
/// through the name of the module; a path into a block of an instance where the module's
/// own block of that name declares the same name; the plain word in every place of its
/// block; with a new name for the name of the one block, of the other, of both; three
/// levels, an array of two instances, 2, 8 and 64 instances, and the module with the
/// block as the module that is compiled. A declaration of a parameter that refers into
/// an instance is no row: the file is refused for it as it is written.
///
/// `$root` in front of the name of the module is a path as without it: the same rows with
/// `$root.mid.lb.c`, in every place, under one, two and three instances. Before, the word
/// behind the block was the net above again (413 S where the text says 410 S), or an error
/// at a line of the text that the compiler makes where the name of the block has a new
/// name; `$root.mid.x1.lb.c`, through an instance, was right and is as it was.
pub fn names_in_every_place() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let into_instance = |word: &Word| word.0.contains("inst_");
    let of_parameter =
        |place: &Place| matches!(place.0, "default" | "range" | "localparam" | "array");
    let word =
        |name: &str| WORDS.iter().find(|word| word.0 == name).expect("the word is in the table");
    let place = |name: &str| {
        PLACES.iter().find(|place| place.0 == name).expect("the place is in the table")
    };
    let mut cases: Vec<Case> = Vec::new();
    for place in &PLACES {
        for word in WORDS.iter().filter(|word| !(of_parameter(place) && into_instance(word))) {
            let name = format!("t_{}_{}", place.0, word.0);
            cases.push(placed(&name, place, word, (false, false), Above::Levels(2)));
        }
    }
    for place in &PLACES_OF_THE_BLOCK {
        for word in &WORDS_OF_THE_BLOCK {
            let name = format!("b_{}_{}", place.0, word.0);
            cases.push(placed(&name, place, word, (false, false), Above::Levels(2)));
        }
    }
    // a new name for `b` of the block of the module, of the leaf, of both
    let reads = [("host", (true, false)), ("leaf", (false, true)), ("both", (true, true))];
    for place in ["default", "value", "statement"].map(place) {
        let words =
            ["own_net", "inst_net", "own_port", "inst_port", "root_own_net", "root_own_port"];
        for word in words.map(word) {
            for (which, reads) in
                reads.iter().filter(|_| !(of_parameter(place) && into_instance(word)))
            {
                let name = format!("m_{}_{}_{which}", place.0, word.0);
                cases.push(placed(&name, place, word, *reads, Above::Levels(2)));
            }
        }
    }
    let shapes = [
        ("s3", Above::Levels(3), false),
        ("s4", Above::Levels(4), false),
        ("sa", Above::Array, false),
        ("s1", Above::Itself, true),
    ];
    let words = [
        "own_port",
        "inst_given",
        "inst_net",
        "root_own_port",
        "root_own_net",
        "root_own_given",
        "root_inst_given",
    ];
    for (said, above, reads) in shapes {
        for place in ["default", "value", "statement"].map(place) {
            for word in words.map(word) {
                if !(of_parameter(place) && into_instance(word)) {
                    let name = format!("{said}_{}_{}", place.0, word.0);
                    cases.push(placed(&name, place, word, (reads, reads), above));
                }
            }
        }
    }
    for count in [2, 8, 64] {
        let above = Above::Count(count);
        let name = format!("s{count}_default_own_port");
        cases.push(placed(&name, place("default"), word("own_port"), (false, false), above));
        let name = format!("s{count}_statement_inst_given");
        cases.push(placed(&name, place("statement"), word("inst_given"), (false, false), above));
        let name = format!("s{count}_value_inst_net_both");
        cases.push(placed(&name, place("value"), word("inst_net"), (true, true), above));
        let name = format!("s{count}_default_root_own_port");
        cases.push(placed(&name, place("default"), word("root_own_port"), (false, false), above));
        let name = format!("s{count}_statement_root_own_net_both");
        cases.push(placed(&name, place("statement"), word("root_own_net"), (true, true), above));
        let name = format!("s{count}_value_root_own_given");
        cases.push(placed(&name, place("value"), word("root_own_given"), (false, false), above));
    }
    let mut found = Found::default();
    check("names_in_every_place", &cases, &mut found)?;
    found.conclude()
}

/// A path from `top` into the block `lb` of its instance `y` (the module of
/// [`hiding_host`], whose variable reads `lb.b`) or of the leaf in it, written in a block
/// `lb` of `top` that declares the same names; in the twin it is `by_hand`
fn read_from_above(
    name: &str,
    written: &str,
    by_hand: &str,
    value: f64,
    reads: bool,
    (array, given): (bool, bool),
) -> Case {
    let host = hiding_host(reads, "    real #q = #lb.b + 5.0;", "", "");
    let leaf = hiding_leaf(reads, "0.0");
    let mid =
        items(&host, Some(("mid", "", ["p", "n", "c"]))).replace("<x1>", "    leaf x1(p, n, c);");
    let modules = format!(
        "{}{}",
        module("leaf", "p, n, c", &items(&leaf, None)),
        module("mid", "p, n, c", &mid)
    );
    let own = |word: &str| {
        format!(
            "    real keep2;\n    analog begin\n        begin : lb\n            parameter real c = 0.25;\n            parameter real b \
             = 0.5;\n            parameter real g = 0.75;\n            keep2 = {word} + 0.0 * (c + b + g);\n        end\n        I(a, \
             b) <+ keep2 * V(a, b);\n    end"
        )
    };
    let assign = if given { "#(.g(3.0)) " } else { "" };
    let range = if array { "[0:1]" } else { "" };
    let top = format!("    mid {assign}y{range}(a, b, b);\n{}", own(written));
    let prefixes: &[&str] = if array { &["y_0__", "y_1__"] } else { &["y__"] };
    let nets = ["a", "b", "b"];
    let mut twin: Vec<String> = Vec::new();
    for prefix in prefixes {
        let x1 = items(&leaf, Some(("twin", &format!("{prefix}x1__"), nets)));
        let part = items(&host, Some(("twin", prefix, nets))).replace("<x1>", &x1);
        twin.push(match given {
            true => part.replacen(
                &format!("real {prefix}g = 1.0;"),
                &format!("real {prefix}g = 3.0;"),
                1,
            ),
            false => part,
        });
    }
    twin.push(own(by_hand));
    let g = (413.0 + if given { 2.0 } else { 0.0 }) * prefixes.len() as f64 + value;
    Case::new(name, modules, &top, &twin.join("\n"), Some(g))
}

/// The leaf of the sources of the second review whose parameter `q` reads the word `word`
/// in its default: a block `lb` with the items `block` that sets `keep`
fn leaf_with_default(block: &str, keep: &str, word: &str) -> String {
    format!(
        "    real #keep;\n    analog begin\n        begin : #lb\n{}\n            #keep = {keep};\n        end\n    end\n    parameter \
         real #q = {word} + 5.0;\n    analog begin\n        I(@p, @n) <+ (#keep + #q) * V(@p, @n);\n        I(@c, @n) <+ 0.5 * V(@c, \
         @n);\n    end",
        indent(&[block], "            ")
    )
}

/// The module `mid(p, n)` of those sources: a net `k` and the items `head`, a block `lb`
/// with the items `block` and the statements `inside`, the statements `after`, and the
/// instance `x1` (`<x1>`) in front of the analog block (`first`) or behind it
fn mid_with_block(head: &str, block: &str, inside: &str, after: &str, first: bool) -> String {
    let analog = format!(
        "    analog begin\n        begin : #lb\n{}\n{inside}        end\n{after}    end",
        indent(&[block], "            ")
    );
    match first {
        true => format!("    electrical #k;\n{head}<x1>\n{analog}"),
        false => format!("    electrical #k;\n{head}{analog}\n<x1>"),
    }
}

/// A word behind a period belongs to what the words in front of it lead to, from the first
/// word on: behind an instance it is a name of the module of that instance, and no name of
/// a block of the module that the path stands in. Before, `x1.lb.g` in a module whose own
/// block `lb` declares `g` was written with what that block's `g` is written with: 418 S
/// where the text says 415 S (the parameter `y__g` of the block of the leaf, where the
/// module above assigns `g`), or an error at a line of the text that the compiler makes.
///
/// A path from the module above into the block of an instance and of the leaf in it, in a
/// block of that name with the same names: to the name that is spelled like a port, like
/// the net above (with and without a new name), like a parameter that is assigned; through
/// the name of the module; into an element of an array of instances. And the sources of
/// the review that found it and the paths in the declaration of a parameter and in the
/// value of an instantiation, each with its twin and its conductance by hand.
///
/// And the sources of the third review: `$root` in front of the name of the module is a
/// path as without it (`$root.leaf.lb.c` is `leaf.lb.c` and `lb.c`). Before, the word
/// behind the block was the net above: 407 S where the text says 404 S beside a parameter
/// of the block with the name of that net, and an error at a line of the text that the
/// compiler makes without one, which compiler `a13644ed` compiled (404 S).
pub fn paths_into_blocks() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // (the case, the path, the path by hand, its value, an array of two, `g` is assigned)
    let above: [(&str, &str, &str, f64, bool, bool); 13] = [
        ("host_port", "y.lb.c", "y__lb.c", 4.0, false, false),
        ("leaf_port", "y.x1.lb.c", "y__x1__lb.c", 20.0, false, false),
        ("host_net", "y.lb.b", "y__lb.b", 7.0, false, false),
        ("leaf_net", "y.x1.lb.b", "y__x1__lb.b", 30.0, false, false),
        ("host_given", "y.lb.g", "y__lb.g", 6.0, false, true),
        ("leaf_given", "y.x1.lb.g", "y__x1__lb.g", 40.0, false, true),
        ("by_module", "top.y.x1.lb.b", "twin.y__x1__lb.b", 30.0, false, false),
        ("array_host", "y[0].lb.b", "y_0__lb.b", 7.0, true, false),
        ("array_leaf", "y[1].x1.lb.c", "y_1__x1__lb.c", 20.0, true, false),
        ("array_leaf_given", "y[1].x1.lb.g", "y_1__x1__lb.g", 40.0, true, true),
        ("root_host_port", "$root.top.y.lb.c", "$root.twin.y__lb.c", 4.0, false, false),
        ("root_leaf_given", "$root.top.y.x1.lb.g", "$root.twin.y__x1__lb.g", 40.0, false, true),
        (
            "root_array_leaf",
            "$root.top.y[1].x1.lb.c",
            "$root.twin.y_1__x1__lb.c",
            20.0,
            true,
            false,
        ),
    ];
    let mut cases: Vec<Case> = Vec::new();
    for (name, written, by_hand, value, array, given) in above {
        let shape = (array, given);
        cases.push(read_from_above(&format!("u_{name}"), written, by_hand, value, false, shape));
        cases.push(read_from_above(
            &format!("u_{name}_reads"),
            written,
            by_hand,
            value,
            true,
            shape,
        ));
    }
    let mut found = Found::default();
    check("paths_into_blocks", &cases, &mut found)?;

    // The sources of the review. `top` has a third node, to which nothing leads from `a`:
    // the current into `a` for each volt from `a` to `b` is held below.
    let leaf_at = |template: &str, prefix: &str, c: &str| {
        items(template, Some(("twin", prefix, ["a", "b", c])))
    };
    let port = "parameter real c = 4.0;";
    let beside = "parameter real c = 4.0;\nparameter real k = 7.0;";
    let (keep, keep2) = ("100.0 * c", "100.0 * c + 0.0 * k");
    let x1k = "    electrical k;\n    leaf x1(a, b, k);";
    let at_k = |template: &str| format!("    electrical k;\n{}", leaf_at(template, "x1__", "k"));
    let mut reviewed: Vec<Case> = Vec::new();
    // (the case, the items of the leaf, the items of `top`, the net at the port `c`)
    let defaults: Vec<(&str, String, &str, &str)> = vec![
        (
            "h4_default_block_parameter_port_beside_net_name",
            leaf_with_default(beside, keep2, "#lb.c"),
            x1k,
            "k",
        ),
        ("h3_default_reads_block_parameter_port", leaf_with_default(port, keep, "#lb.c"), x1k, "k"),
        (
            "h3_default_reads_block_parameter_other",
            leaf_with_default("parameter real w = 4.0;", "100.0 * w", "#lb.w"),
            x1k,
            "k",
        ),
        ("h4_default_by_module_name", leaf_with_default(beside, keep2, "@m.#lb.c"), x1k, "k"),
        (
            "h4_default_port_open",
            leaf_with_default(beside, keep2, "#lb.c"),
            "    leaf x1(a, b);",
            "",
        ),
        (
            "h4_default_port_at_bus_bit",
            leaf_with_default(beside, keep2, "#lb.c"),
            "    electrical [0:1] w;\n    leaf x1(a, b, w[1]);",
            "w[1]",
        ),
    ];
    for (name, template, top, c) in &defaults {
        let twin = match *c {
            "k" => at_k(template),
            "" => {
                format!("    electrical x1__open__c;\n{}", leaf_at(template, "x1__", "x1__open__c"))
            }
            c => format!("    electrical [0:1] w;\n{}", leaf_at(template, "x1__", c)),
        };
        reviewed.push(case(name, "p, n, c", template, "", top, &twin, 409.0));
    }
    let two = leaf_with_default(beside, keep2, "#lb.c");
    reviewed.push(case(
        "h4_default_array_of_instances",
        "p, n, c",
        &two,
        "",
        "    electrical k;\n    leaf x1[0:1](a, b, k);",
        &format!("{}\n{}", at_k(&two).replace("x1__", "x1_0__"), leaf_at(&two, "x1_1__", "k")),
        818.0,
    ));

    // the value that an instantiation in `mid` assigns: `{l}` is a name of the block, which
    // the twin writes with a name of its own where the block reads a net of that name
    let conducts = "    parameter real #g = 2.0;\n    analog begin\n        I(@p, @n) <+ #g * V(@p, @n);\n        I(@c, @n) <+ 0.5 * \
                    V(@c, @n);\n    end";
    let set = |keep: &str| format!("            #keep = {keep};\n");
    let kept = "        I(@p, @n) <+ #keep * V(@p, @n);\n";
    // (the case, the items of the block, what `keep` is, a statement of the block, the name,
    // what stands in front of the path)
    let values: [(&str, &str, &str, &str, &str, &str); 7] = [
        (
            "h4_value_block_parameter_port_beside_net_name",
            "parameter real {l} = 4.0;\nparameter real a = 7.0;",
            "100.0 * {l} + 0.0 * a",
            "",
            "p",
            "",
        ),
        // the third review: 412 S before
        (
            "x_root_value",
            "parameter real {l} = 4.0;\nparameter real a = 7.0;",
            "100.0 * {l} + 0.0 * a",
            "",
            "p",
            "$root.@m.",
        ),
        (
            "x_modname_value",
            "parameter real {l} = 4.0;\nparameter real a = 7.0;",
            "100.0 * {l} + 0.0 * a",
            "",
            "p",
            "@m.",
        ),
        (
            "h4_value_block_localparam_port_beside_net_name",
            "localparam real {l} = 4.0;\nlocalparam real a = 7.0;",
            "100.0 * {l} + 0.0 * a",
            "",
            "p",
            "",
        ),
        (
            "h3_value_reads_block_parameter_port",
            "parameter real {l} = 4.0;",
            "100.0 * {l}",
            "",
            "p",
            "",
        ),
        (
            "h3_value_reads_block_parameter_other",
            "parameter real {l} = 4.0;",
            "100.0 * {l}",
            "",
            "q",
            "",
        ),
        (
            "h4_value_block_parameter_made_name",
            "parameter real {l} = 4.0;",
            "0.0",
            "            I(@p, @n) <+ 100.0 * {l} * V(@p, @n);\n",
            "a",
            "",
        ),
    ];
    for (name, block, keep, inside, local, front) in values {
        let after = if inside.is_empty() { kept } else { "" };
        let stmts = format!("{}{inside}", set(keep));
        let mid = mid_with_block("    real #keep;\n", block, &stmts, after, false);
        let path = front.replace("@m", "mid");
        let written = items(&mid.replace("{l}", local), Some(("mid", "", ["p", "n", ""])))
            .replace("<x1>", &format!("    leaf #(.g({path}lb.{local} + 5.0)) x1(p, n, k);"));
        let modules = format!(
            "{}{}",
            module("leaf", "p, n, c", &items(conducts, None)),
            module("mid", "p, n", &written)
        );
        // the name of the block by hand: its own where the block reads the net `a`
        let by_hand = if inside.is_empty() { local } else { "of_lb" };
        let path = front.replace("@m", "twin");
        let x1 = leaf_at(conducts, "y__x1__", "y__k").replacen(
            "y__x1__g = 2.0",
            &format!("y__x1__g = {path}y__lb.{by_hand} + 5.0"),
            1,
        );
        let twin = leaf_at(&mid.replace("{l}", by_hand), "y__", "").replace("<x1>", &x1);
        reviewed.push(Case::new(name, modules, "    mid y(a, b);", &twin, Some(409.0)));
    }

    // a path into the block `lb` of the instance, in a block `lb` with the same name
    let leaf_with = |block: &str, keep: &str| {
        format!(
            "    real #keep;\n    analog begin\n        begin : #lb\n{}\n            #keep = {keep};\n        end\n        I(@p, @n) <+ \
             #keep * V(@p, @n);\n        I(@c, @n) <+ 0.5 * V(@c, @n);\n    end",
            indent(&[block], "            ")
        )
    };
    let given = leaf_with(
        "parameter real g = 4.0;\nparameter real y__g = 7.0;",
        "100.0 * g + 9.0 + 0.0 * y__g",
    );
    let reads = |node: &str, local: &str| {
        format!("            I({node}, @n) <+ ({local} + {{w}}) * V({node}, @n);\n")
    };
    // (the case, the items of the leaf, the declaration and the statements of the block of
    // `mid`, the name that both blocks declare and what the twin writes for that of `mid`,
    // the instantiation of `mid`)
    let paths: Vec<(&str, String, &str, String, [&str; 2], &str)> = vec![
        (
            "h4_path_into_instance_block_given_name",
            given.clone(),
            "integer g;\ng = 2;",
            reads("@p", "g"),
            ["g", "g"],
            "    mid #(.g(3.0)) y(a, b);",
        ),
        (
            "h4_path_into_instance_block_not_given",
            given,
            "integer g;\ng = 2;",
            reads("@p", "g"),
            ["g", "g"],
            "    mid y(a, b);",
        ),
        (
            "h4_path_into_instance_block_port_name",
            leaf_with("parameter real p = 4.0;", "100.0 * p + 9.0"),
            "integer p;\np = 2;",
            reads("@m.@p", "p"),
            ["p", "p"],
            "    mid y(a, b);",
        ),
        (
            "h3_mid_block_and_instance_block_same_names",
            leaf_with("parameter real a = 4.0;", "100.0 * a + 9.0"),
            "real {l};\n{l} = 2.0;",
            reads("@p", "{l}"),
            ["a", "of_lb"],
            "    mid y(a, b);",
        ),
    ];
    for (name, leaf, block, inside, [local, by_hand], inst) in &paths {
        let head = if name.contains("given") { "    parameter real #g = 1.0;\n" } else { "" };
        let mid = mid_with_block(head, block, inside, "", true);
        let word = format!("lb.{local}");
        let written = items(&mid.replace("{l}", local), Some(("mid", "", ["p", "n", ""])))
            .replace("<x1>", "    leaf x1(p, n, k);")
            .replace("{w}", &format!("x1.{word}"));
        let modules = format!(
            "{}{}",
            module("leaf", "p, n, c", &items(leaf, None)),
            module("mid", "p, n", &written)
        );
        let twin = leaf_at(&mid.replace("{l}", by_hand), "y__", "")
            .replace("<x1>", &leaf_at(leaf, "y__x1__", "y__k"))
            .replace("{w}", &format!("y__x1__{word}"));
        let twin = match inst.contains("#(") {
            true => twin.replacen("real y__g = 1.0;", "real y__g = 3.0;", 1),
            false => twin,
        };
        reviewed.push(Case::new(name, modules, inst, &twin, Some(415.0)));
    }

    // The sources of the third review, and what can stand in such a path: `$root` in front
    // of the name of the module. `{w}` is the path, and `{l}` a name of the block that the
    // twin writes with a name of its own, where the block reads the net `a`.
    let reading = |head: &str, block: &str, keep: &str, inside: &str, after: &str| {
        format!(
            "{head}    real #keep;\n    analog begin\n        begin : #lb\n{}\n            #keep = {keep};\n{inside}        \
             end\n{after}        I(@p, @n) <+ #keep * V(@p, @n);\n        I(@c, @n) <+ 0.5 * V(@c, @n);\n    end",
            indent(&[block], "            ")
        )
    };
    let keep3 = "100.0 * c + 0.0 * k + 0.0 * V(@p, @n)";
    let (inside, level) = ("            #keep = #keep + {w};\n", "        #keep = #keep + {w};\n");
    let in_lc = |stmt: &str| format!("        begin : #lc\n{stmt}        end\n");
    let at_level = |block: &str, keep: &str, path: &str| {
        reading("", block, keep, "", level).replace("{w}", path)
    };
    let beside_lc = |path: &str| {
        reading("", beside, keep2, "", &format!("{}{level}", in_lc(""))).replace("{w}", path)
    };
    let root = "$root.@m.#lb.c";
    let in_default = "    parameter real #g = 2.0;\n    real #keep;\n    analog begin\n        begin : #lb\n            parameter real c \
                      = 4.0;\n            parameter real g = 6.0;\n            parameter real {l} = 8.0;\n            #keep = 1000.0 * \
                      c + 100.0 * g + 10.0 * {l} + 0.0 * V(@p, @n);\n        end\n    end\n    parameter real #d = $root.@m.#lb.c + \
                      0.25;\n    analog begin\n        I(@p, @n) <+ (#keep + #d) * V(@p, @n);\n        I(@c, @n) <+ 0.5 * V(@c, \
                      @n);\n    end";
    let assigned = "    parameter real #g = 2.0;\n    real #keep;\n    analog begin\n        begin : #lb\n            parameter real g = \
                    6.0;\n            #keep = 100.0 * g;\n        end\n        #keep = #keep + $root.@m.#lb.g + 10.0 * @m.#lb.g;\n        \
                    I(@p, @n) <+ (#keep + 1000.0 * #g) * V(@p, @n);\n        I(@c, @n) <+ 0.5 * V(@c, @n);\n    end";
    let in_block = "parameter real k = 7.0;\nbegin : in\n    parameter real c = 4.0;\n    #keep = 100.0 * c + 0.0 * k;\nend";
    let array = "real c[0:1];\nreal k;\nc[0] = 4.0;\nc[1] = 0.5;\nk = 7.0;";
    let of_loop = format!(
        "        for (#i = 0; #i < 1; #i = #i + 1) begin : #gl\n            parameter real c = 4.0;\n            parameter real k = \
         7.0;\n            #keep = #keep + 0.0 * (c + k);\n        end\n{level}"
    );
    // (the case, the macros of the file, the items of the leaf, the conductance)
    let rooted: Vec<(&str, &str, String, f64)> = vec![
        // the three sealed sources: 407 S, and two errors at the compiler's text before
        ("h2_root_module_path_to_own_block_port", "", at_level(beside, keep3, root), 404.0),
        (
            "h2_root_module_path_to_own_block_made",
            "",
            at_level(
                "parameter real {l} = 4.0;",
                "100.0 * {l} + 0.0 * V(@p, @n)",
                "$root.@m.#lb.{l}",
            ),
            404.0,
        ),
        ("h2_root_module_path_in_default", "", in_default.to_owned(), 4684.25),
        // the path in a block beside the block (407 S before) and in the block itself
        (
            "x_root_beside",
            "",
            reading("", beside, keep2, "", &in_lc(inside)).replace("{w}", root),
            404.0,
        ),
        (
            "x_root_inside",
            "",
            reading("", beside, keep2, inside, &in_lc("")).replace("{w}", root),
            404.0,
        ),
        // without the parameter `k`, and through a block in a block: compiler `a13644ed`
        // compiled these two (404 S); errors at the compiler's text before
        ("r_root_block_parameter_alone", "", at_level(port, keep, root), 404.0),
        (
            "r_root_block_in_block",
            "",
            at_level(in_block, "#keep + 0.0 * k", "$root.@m.#lb.in.c"),
            404.0,
        ),
        // what stands between the words of the path, and behind them
        (
            "k_root_blanks_comments_lines",
            "",
            at_level(
                beside,
                keep3,
                "$root /* x */ . // y.z\n            @m\n            .\t#lb . /* lb.k */ c",
            ),
            404.0,
        ),
        ("k_root_escaped_names", "", at_level(beside, keep3, "$root.\\@m .\\#lb .\\c "), 404.0),
        (
            "k_root_from_macros",
            "`define RT $root\n`define WRD c\n",
            at_level(beside, keep3, "`RT.@m.#lb.`WRD"),
            404.0,
        ),
        (
            "k_root_two_paths",
            "",
            at_level(beside, keep3, "$root.@m.#lb.k - $root.@m.#lb.c + 1.0"),
            404.0,
        ),
        (
            "k_root_index_behind_the_word",
            "",
            at_level(
                array,
                "100.0 * c[0] + 0.0 * k + 0.0 * V(@p, @n)",
                "$root.@m.#lb.c[0] + 7.0 * $root.@m.#lb.c[1]",
            ),
            407.5,
        ),
        (
            "k_root_block_of_a_genvar_loop",
            "",
            reading("    genvar #i;\n", "parameter real w = 4.0;", "100.0 * w", "", &of_loop)
                .replace("{w}", "$root.@m.#gl.c"),
            404.0,
        ),
        // the controls: the name of the module without `$root`, the path alone, and `$root`
        // under a parameter that the instantiation assigns
        ("x_modname_level", "", beside_lc("@m.#lb.c"), 404.0),
        ("x_plain_level", "", beside_lc("#lb.c"), 404.0),
        ("h2_root_module_path_to_own_block_assigned", "", assigned.to_owned(), 3666.0),
    ];
    for (name, macros, template, g) in &rooted {
        let assign = if template.contains("real #g = 2.0;") { "#(.g(3.0)) " } else { "" };
        let top = format!("    electrical k;\n    leaf {assign}x1(a, b, k);");
        let twin =
            at_k(&template.replace("{l}", "of_lb")).replacen("x1__g = 2.0;", "x1__g = 3.0;", 1);
        let leaf = module("leaf", "p, n, c", &items(&template.replace("{l}", "a"), None));
        reviewed.push(Case::new(name, format!("{macros}{leaf}"), &top, &twin, Some(*g)));
    }
    // the control through an instance: `$root.mid.x1.lb.q` in a block `lb` of `mid` with a `q`
    let leaf = "    parameter real #g = 2.0;\n    real #keep;\n    analog begin\n        begin : #lb\n            parameter real q = \
                4.0;\n            #keep = 100.0 * q;\n        end\n        I(@p, @n) <+ (#keep + #g) * V(@p, @n);\n        I(@c, @n) <+ \
                0.5 * V(@c, @n);\n    end";
    let mid = mid_with_block(
        "",
        "real q;\nq = 7.0;",
        "            I(@p, @n) <+ (10.0 * q + {w}) * V(@p, @n);\n",
        "        I(@p, @n) <+ (0.0) * V(@p, @n);\n",
        true,
    );
    let written = items(&mid.replace("{w}", "$root.@m.x1.lb.q"), Some(("mid", "", ["p", "n", ""])))
        .replace("<x1>", "    leaf x1(p, n, k);");
    let modules = format!(
        "{}{}",
        module("leaf", "p, n, c", &items(leaf, None)),
        module("mid", "p, n", &written)
    );
    let twin = leaf_at(&mid.replace("{w}", "$root.@m.#x1__lb.q"), "y__", "")
        .replace("<x1>", &leaf_at(leaf, "y__x1__", "y__k"));
    reviewed.push(Case::new(
        "h2_root_module_path_into_instance_in_block_of_that_name",
        modules,
        "    mid y(a, b);",
        &twin,
        Some(476.0),
    ));
    let of_twins = check_and_keep("paths_into_blocks", &reviewed, &mut found)?;
    for (mode, (said, ..)) in MODES.iter().enumerate() {
        for (k, case) in reviewed.iter().enumerate() {
            found.checks += 1;
            // the modules of the case in this way, as they were compiled for its twin
            let libs = of_twins[mode][k].clone();
            let top = libs.ok().and_then(|libs| find(libs, "top"));
            let residual = top.and_then(|top| seen(top, 0, &[]).residuals.first().copied());
            let got = residual.map(|(resistive, _)| resistive / (voltage(0, 0) - voltage(1, 0)));
            let g = case.g.unwrap_or_default();
            if !got.is_some_and(|got| (got - g).abs() <= 1e-9 * g) {
                found.wrong.push(format!("{}{said}: {got:?} S into a, expected {g} S", case.name));
            }
        }
    }

    // In the block of `top` the path is beside a potential of the net `k`, which the block
    // hides with a variable: the twin writes that variable with a name of its own.
    let top_block = |x1: &str, local: &str, path: &str, net: &str| {
        format!(
            "    electrical k;\n{x1}\n    analog begin : lb\n        real {local};\n        {local} = 2.0;\n        I(a, b) <+ \
             ({local} + {path} + 3.0 * V({net}, b)) * V(a, b);\n    end"
        )
    };
    let leaf = leaf_with("parameter real k = 4.0;", "100.0 * k + 9.0");
    reviewed = vec![case(
        "h3_top_block_and_instance_block_same_names",
        "p, n, c",
        &leaf,
        "",
        &top_block("    leaf x1(a, b, k);", "k", "x1.lb.k", "x1.c"),
        &top_block(&leaf_at(&leaf, "x1__", "k"), "of_lb", "x1__lb.k", "k"),
        415.0,
    )];
    check("paths_into_blocks", &reviewed, &mut found)?;

    // the two refusals of the review, with U+0001 in comments: the one message, at its place
    let said = |block: &str, of: &str| {
        format!(
            "parameter 'g' of instance 'x1' (module 'leaf') and variable 'x1__g' of block '{block}' of module '{of}' both have \
             the name 'x1__g' where the instances are flattened: rename the instance or that item of the module"
        )
    };
    let head = "`include \"disciplines.vams\"\n";
    let inst =
        "    electrical k;\n    // x\u{1}y\n    leaf x1(a, b, k); // HERE x\u{1}y\n    // x\u{1}y";
    let g1 = format!(
        "{head}{}{}",
        module(
            "leaf",
            "p, n, c",
            "    real keep;\n    parameter real g = 2.0;\n    analog begin\n        // x\u{1}y\n        keep = 0.0;\n        // \
             x\u{1}y\n        I(p, n) <+ keep * V(p, n);\n        I(c, n) <+ 0.5 * V(c, n);\n        I(p, n) <+ g * V(p, n);\n    end"
        ),
        module(
            "top",
            "a, b",
            &format!(
                "{inst}\n    analog begin : blk\n        real x1__g;\n        // x\u{1}y\n        x1__g = 7.0;\n        I(a, b) <+ 100.0 \
                 * x1__g * V(a, b);\n    end"
            )
        )
    );
    let h1 = format!(
        "{head}{}{}",
        module(
            "leaf",
            "p, n, c",
            "    real keep;\n    parameter real g = 2.0;\n    analog begin\n        // x\u{1}y\n        begin : lb\n            real \
             x1__g;\n            x1__g = 7.0;\n            // x\u{1}y\n            keep = 100.0 * x1__g;\n        end\n        I(p, n) \
             <+ keep * V(p, n);\n        I(c, n) <+ 0.5 * V(c, n);\n        I(p, n) <+ g * V(p, n);\n    end"
        ),
        module("top", "a, b", inst)
    );
    let (in_top, in_leaf) = (said("blk", "top"), said("lb", "leaf"));
    let refusals = [
        ("q1_ref_g1_1", g1, Refused::At(&in_top, 21, 10)),
        ("q1_ref_h1_1", h1, Refused::At(&in_leaf, 25, 10)),
    ];
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        for (name, src, how) in &refusals {
            found.checks += 1;
            if let Some(what) = not_refused(&format!("paths_into_blocks_{name}"), src, mode, *how)?
            {
                found.wrong.push(format!("{name}{way}: {what}"));
            }
        }
    }
    found.conclude()
}

/// The lines of the block `lb` of [`rooted_leaf`]: 400 S
const ROOTED_LB: &str = "parameter real q = 4.0;\n#keep = 100.0 * q;";

/// The items of the leaf of [`paths_behind_root`]: 402 S between `p` and `n` by itself (2 S
/// of `g` and what its block `lb` with the lines `lb` sets `keep` to) and `e`, and 0.5 S
/// from `c` to `n`. `head` are items of the module, `block` statements in front of the
/// contribution and `stmt` statements behind it.
fn rooted_leaf(lb: &str, [head, block, e, stmt]: [&str; 4]) -> String {
    format!(
        "    parameter real #g = 2.0;\n{head}    real #keep;\n    analog begin\n        begin : #lb\n{}\n        end\n{block}        \
         I(@p, @n) <+ (#keep + #g + {e}) * V(@p, @n);\n{stmt}        I(@c, @n) <+ 0.5 * V(@c, @n);\n    end",
        indent(&[lb], "            ")
    )
}

/// The items `template` by hand, see [`items`], with the value `value` of the parameter
/// `param` in place of its default `default` where an instantiation assigns one
fn assigned(
    template: &str,
    prefix: &str,
    nets: [&str; 3],
    [param, default, value]: [&str; 3],
) -> String {
    let text = items(template, Some(("twin", prefix, nets)));
    match value.is_empty() {
        true => text,
        false => text.replacen(
            &format!("real {prefix}{param} = {default};"),
            &format!("real {prefix}{param} = {value};"),
            1,
        ),
    }
}

/// The cases as [`check`] holds them, and the current into `a` of `top` for each volt from
/// `a` to `b` where a case says it: nothing leads from `a` to a third node of `top`
fn check_current(group: &str, cases: &[Case], found: &mut Found) -> Result<()> {
    let of_twins = check_and_keep(group, cases, found)?;
    for (mode, (said, ..)) in MODES.iter().enumerate() {
        for (k, case) in cases.iter().enumerate() {
            let Some(g) = case.g else { continue };
            found.checks += 1;
            // the modules of the case in this way, as they were compiled for its twin
            let libs = of_twins[mode][k].clone();
            let top = libs.ok().and_then(|libs| find(libs, "top"));
            let residual = top.and_then(|top| seen(top, 0, &[]).residuals.first().copied());
            let got = residual.map(|(resistive, _)| resistive / (voltage(0, 0) - voltage(1, 0)));
            if !got.is_some_and(|got| (got - g).abs() <= 1e-9 * g) {
                found.wrong.push(format!("{}{said}: {got:?} S into a, expected {g} S", case.name));
            }
        }
    }
    Ok(())
}

/// The items of a module between `p` and `n` that has a block `lb` (`q` 50), a block of the
/// name `block` (`q2` 5), a parameter `h` (20) and the items `inst`, and `e` S; its names
/// have `prefix` in front
fn block_host(prefix: &str, block: &str, [p, n]: [&str; 2], inst: &str, e: &str) -> String {
    format!(
        "    parameter real {prefix}h = 20.0;\n{inst}\n    real {prefix}tk;\n    analog begin\n        begin : {prefix}lb\n            \
         parameter real q = 50.0;\n            {prefix}tk = 0.0 * q;\n        end\n        begin : {prefix}{block}\n            \
         parameter real q2 = 5.0;\n            {prefix}tk = {prefix}tk + 0.0 * q2;\n        end\n        I({p}, {n}) <+ \
         ({prefix}tk + {e}) * V({p}, {n});\n    end"
    )
}

/// The items of a module with an instance of its own name (`<i>`, of the leaf of
/// [`rooted_leaf`] with its ports the other way round: 403.5 S), and `e` S: a parameter
/// `h`, a block `lb` with the parameters `q` (50) and `r2` and the last lines `own`, and a
/// block `lb2` with `r`. `head` are items behind the instance, `block` statements in front
/// of the contribution and `stmt` statements behind it.
fn local_host([head, block, e, stmt, own]: [&str; 5]) -> String {
    format!(
        "    parameter real #h = 20.0;\n<i>\n{head}    real #tk;\n    analog begin\n        begin : #lb\n            parameter real \
         q = 50.0;\n            parameter real r2 = 70.0;\n{}\n        end\n        begin : #lb2\n            parameter real r = \
         60.0;\n            #tk = #tk + 0.0 * r;\n        end\n{block}        I(@p, @n) <+ (#tk + {e}) * V(@p, @n);\n{stmt}    end",
        indent(&[if own.is_empty() { "#tk = 0.0 * (q + r2);" } else { own }], "            ")
    )
}

/// The module `i` of [`local_host`] with the items `texts` as they are written and by hand
/// (`{i}` is its name): the module of its instance, whose block `lb` has the lines `lb`;
/// its items with the nets `p` and `n` at its ports and the instance `i` (an array of two
/// with `range`); and its items by hand under `prefix` between `a` and `b`. `<x2>` and
/// `</x2>` are around the value of the parameter `g` of a second instance `x2`.
fn local(
    i: &str,
    range: bool,
    lb: &str,
    texts: &[[&str; 5]; 2],
    [p, n]: [&str; 2],
    prefix: &str,
) -> [String; 3] {
    let inner = rooted_leaf(lb, ["", "", "0.0", ""]);
    // `text` with what `make` writes for the value of the second instance
    let second = |text: String, make: &dyn Fn(&str) -> String| match text.split_once("<x2>") {
        Some((front, rest)) => {
            let (value, behind) = rest.split_once("</x2>").expect("the value has its end");
            format!("{front}{}{behind}", make(value))
        }
        None => text,
    };
    let index = if range { "[0:1]" } else { "" };
    let written = items(&local_host(texts[0]).replace("{i}", i), Some((i, "", [p, n, ""])))
        .replace("<i>", &format!("    leaf #(.g(3.0)) {i}{index}({n}, {p}, {n});"));
    let written = second(written, &|value| format!("    leaf #(.g({value})) x2({n}, {p}, {n});"));
    let of = |inst: &str, g: &str| {
        assigned(&inner, &format!("{prefix}{inst}__"), ["b", "a", "b"], ["g", "2.0", g])
    };
    let insts = match range {
        true => format!("{}\n{}", of(&format!("{i}_0"), "3.0"), of(&format!("{i}_1"), "3.0")),
        false => of(i, "3.0"),
    };
    let nets = Some(("twin", prefix, ["a", "b", ""]));
    let by_hand = items(&local_host(texts[1]).replace("{i}", i), nets).replace("<i>", &insts);
    let by_hand = second(by_hand, &|value| of("x2", value));
    [module("leaf", "p, n, c", &items(&inner, None)), written, by_hand]
}

/// `$root` in front of the name of the module is that module, in the argument of a
/// hierarchy detection function as in every other path: `$param_given($root.leaf.g)` in an
/// instantiated `leaf` is what `$param_given(leaf.g)` and `$param_given(g)` are there, and
/// so is `$port_connected($root.leaf.c)`. Before, the first was 0 where the instantiation
/// assigns `g` (403 S where the text says 503 S, without a message), and the second was an
/// error at a line of the text that the compiler makes.
///
/// Behind `$root` the first name is the module, also where a block of the module has that
/// name (`begin : leaf` in `leaf`): `$root.leaf.lb.q` is the parameter of the block `lb`
/// and `$root.leaf.leaf.q2` that of the block `leaf`. Before, each was an error at a line
/// of the text that the compiler makes. Without `$root` the name is that block, as where
/// the module is compiled by itself: also for a name of it that is spelled like a port
/// (an error at the compiler's text before) and in `$param_given` (503 S for 403 S before).
///
/// An instance that is named like the module it stands in (`leaf mid(...)` in `mid`) is
/// what that name is in the module, as a block of that name is: "The ambiguity is resolved
/// by giving priority to the local scope" (Verilog-AMS 2023, 6.2.1). `mid.lb.q` is the
/// parameter of the block of the instance (453 S where the text says 407 S before), and
/// `$root.mid.lb.q` that of the block of the module. A name behind it that only the module
/// has is one error of the file as it is written, as it was.
///
/// Rows: the sources of the review that found the four, each with its twin and its
/// conductance by hand; the function by name, by order and through an alias; in a block,
/// a condition, the default and the range of a parameter, a localparam, the first value of
/// a variable, an analog function, `analog initial` and the value of an instantiation;
/// the port at a net, at a bit of a bus, left open, by name; with blanks, comments, line
/// ends and escaped names; one, two and three levels, an array of instances, 2, 8 and 64
/// instances, and the module with the instance of its own name as the module that is
/// compiled.
pub fn paths_behind_root() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let group = "paths_behind_root";
    let leaf = |e: &str| rooted_leaf(ROOTED_LB, ["", "", e, ""]);
    let placed = |head: &str, block: &str, e: &str| rooted_leaf(ROOTED_LB, [head, block, e, ""]);
    // `top` with the items `top`: nets and instantiations of the leaf `written`. Its twin has
    // the leaf `hand` once for each of `prefixes`, with the net `c` at its third port (none:
    // the port is left open) and the value 3 of `g` where `top` assigns one.
    let build = |name: &str,
                 macros: &str,
                 [written, hand]: [&str; 2],
                 top: &str,
                 prefixes: &[&str],
                 c: &str,
                 g: f64| {
        let value = if top.contains("#(") { "3.0" } else { "" };
        let nets = top.lines().filter(|line| line.contains("electrical"));
        let mut twin: Vec<String> = nets.map(str::to_owned).collect();
        for prefix in prefixes {
            let open = format!("{prefix}open__c");
            if c.is_empty() {
                twin.push(format!("    electrical {open};"));
            }
            let c = if c.is_empty() { open.as_str() } else { c };
            twin.push(assigned(hand, prefix, ["a", "b", c], ["g", "2.0", value]));
        }
        let modules = format!("{macros}{}", module("leaf", "p, n, c", &items(written, None)));
        Case::new(name, modules, top, &twin.join("\n"), Some(g))
    };
    let mut cases: Vec<Case> = Vec::new();

    // `$param_given`: 100 S where the instantiation assigns `g`
    let one = "100.0 * 1";
    let given = "100.0 * $param_given($root.@m.#g)";
    let x1 = "    leaf #(.g(3.0)) x1(a, b, b);";
    let bare = "    leaf x1(a, b, b);";
    let aliased = |e: &str| {
        leaf(e).replacen("    real #keep;", "    aliasparam #ga = #g;\n    real #keep;", 1)
    };
    let alias = "100.0 * $param_given($root.@m.#ga) + 1000.0 * $param_given(#ga) + 10000.0 * $param_given(@m.#ga)";
    let alias_one = "100.0 * 1 + 1000.0 * 1 + 10000.0 * 1";
    let lb_g = "parameter real q = 4.0;\nparameter real #g = 6.0;\n#keep = 100.0 * q + 0.0 * #g;";
    let of_block = rooted_leaf(lb_g, ["", "", "100.0 * $param_given($root.@m.#lb.#g)", ""]);
    let block = |decl: &str, e: &str| {
        format!("        begin : #lc\n{decl}            #keep = #keep + {e};\n        end\n")
    };
    let hides = "            parameter real #g = 6.0;\n";
    let function = |e: &str| {
        format!(
            "    analog function real #f;\n        input x;\n        real x;\n        #f = x * {e};\n    endfunction\n"
        )
    };
    let initial =
        |e: &str| format!("    real #v;\n    analog initial begin\n        #v = {e};\n    end\n");
    let all = "100.0 * $param_given($root.@m.#g) + 10.0 * $param_given(@m.#g) + $param_given(#g) + 1000.0 * \
               $param_given($root.@m.#g)";
    // (the case, the leaf as it is written and by hand, the instantiation, the conductance)
    let functions: Vec<(&str, [String; 2], &str, f64)> = vec![
        // the review's smallest source: 403 S before
        ("x_pg_root", [leaf(given), leaf(one)], x1, 503.0),
        ("pg_root_by_order", [leaf(given), leaf(one)], "    leaf #(3.0) x1(a, b, b);", 503.0),
        (
            "pg_root_blanks_comments_lines",
            [
                leaf("100.0 * $param_given( $root /* x */ . // y.z\n            @m\n            .\t#g )"),
                leaf(one),
            ],
            x1,
            503.0,
        ),
        ("pg_root_escaped_names", [leaf("100.0 * $param_given($root.\\@m .\\#g )"), leaf(one)], x1, 503.0),
        ("pg_root_beside_the_others", [leaf(all), leaf("100.0 * 1 + 10.0 * 1 + 1 + 1000.0 * 1")], x1, 1514.0),
        // an alias of the parameter, given by the name and by the alias: 1403 S before
        ("x_pg_root_alias", [aliased(alias), aliased(alias_one)], x1, 11503.0),
        (
            "pg_root_alias_by_the_alias",
            [aliased(alias), aliased(alias_one)],
            "    leaf #(.ga(3.0)) x1(a, b, b);",
            11503.0,
        ),
        // the places
        ("pg_root_in_a_block", [placed("", &block("", given), "0.0"), placed("", &block("", one), "0.0")], x1, 503.0),
        (
            "pg_root_in_a_block_that_hides_the_parameter",
            [placed("", &block(hides, given), "0.0"), placed("", &block(hides, one), "0.0")],
            x1,
            503.0,
        ),
        (
            "pg_root_in_a_condition",
            [
                placed("", "        if ($param_given($root.@m.#g)) #keep = #keep + 100.0;\n", "0.0"),
                placed("", "        if (1) #keep = #keep + 100.0;\n", "0.0"),
            ],
            x1,
            503.0,
        ),
        (
            "pg_root_in_a_default",
            [
                placed(&format!("    parameter real #d = {given};\n"), "", "#d"),
                placed(&format!("    parameter real #d = {one};\n"), "", "#d"),
            ],
            x1,
            503.0,
        ),
        // the default of `d` is in its range only where the function is 1
        (
            "pg_root_in_a_range",
            [
                placed("    parameter real #d = 1.5 from [0.0:1.0 + $param_given($root.@m.#g)];\n", "", "0.0 * #d"),
                placed("    parameter real #d = 1.5 from [0.0:1.0 + 1];\n", "", "0.0 * #d"),
            ],
            x1,
            403.0,
        ),
        (
            "pg_root_in_a_localparam",
            [
                placed(&format!("    localparam real #d = {given};\n"), "", "#d"),
                placed(&format!("    localparam real #d = {one};\n"), "", "#d"),
            ],
            x1,
            503.0,
        ),
        (
            "pg_root_in_a_variable",
            [
                placed(&format!("    real #v = {given};\n"), "", "#v"),
                placed(&format!("    real #v = {one};\n"), "", "#v"),
            ],
            x1,
            503.0,
        ),
        (
            "pg_root_in_a_function",
            [placed(&function(given), "", "#f(1.0)"), placed(&function(one), "", "#f(1.0)")],
            x1,
            503.0,
        ),
        (
            "pg_root_in_analog_initial",
            [placed(&initial(given), "", "#v"), placed(&initial(one), "", "#v")],
            x1,
            503.0,
        ),
        // the controls: nothing assigned, the name alone, behind the name of the module, and
        // a path into a block, which is the parameter of the block
        ("pg_root_not_assigned", [leaf(given), leaf(given)], bare, 402.0),
        ("pg_root_alias_not_assigned", [aliased(alias), aliased(alias)], bare, 402.0),
        ("x_pg_plain", [leaf("100.0 * $param_given(#g)"), leaf(one)], x1, 503.0),
        ("x_pg_mod", [leaf("100.0 * $param_given(@m.#g)"), leaf(one)], x1, 503.0),
        ("x_pg_root_block", [of_block.clone(), of_block], x1, 403.0),
    ];
    for (name, texts, top, g) in &functions {
        cases.push(build(
            name,
            "",
            [texts[0].as_str(), texts[1].as_str()],
            top,
            &["x1__"],
            "b",
            *g,
        ));
    }
    cases.push(build(
        "pg_root_from_macros",
        "`define RT $root\n`define WRD g\n",
        [&leaf("100.0 * $param_given(`RT.@m.`WRD)"), &leaf(one)],
        x1,
        &["x1__"],
        "b",
        503.0,
    ));

    // `$port_connected`: 100 S where the port `c` is connected
    let connected = "100.0 * $port_connected($root.@m.@c)";
    let zero = "100.0 * 0";
    let open = "    leaf #(.g(3.0)) x1(a, b);";
    let xk = "    electrical k;\n    leaf #(.g(3.0)) x1(a, b, k);";
    let hides = "            real c;\n";
    // (the case, the leaf as it is written and by hand, the items of `top`, the net at
    // the port, the conductance)
    let ports: Vec<(&str, [String; 2], &str, &str, f64)> = vec![
        // the review's two sources: errors at the compiler's text before
        ("x_pc_root_connected", [leaf(connected), leaf(one)], xk, "k", 503.0),
        ("x_pc_root_open", [leaf(connected), leaf(zero)], open, "", 403.0),
        (
            "pc_root_by_name",
            [leaf(connected), leaf(one)],
            "    electrical k;\n    leaf #(.g(3.0)) x1(.p(a), .n(b), .c(k));",
            "k",
            503.0,
        ),
        (
            "pc_root_by_name_open",
            [leaf(connected), leaf(zero)],
            "    leaf #(.g(3.0)) x1(.p(a), .n(b));",
            "",
            403.0,
        ),
        (
            "pc_root_at_a_bit_of_a_bus",
            [leaf(connected), leaf(one)],
            "    electrical [0:1] w;\n    leaf #(.g(3.0)) x1(a, b, w[1]);",
            "w[1]",
            503.0,
        ),
        (
            "pc_root_blanks_comments_lines",
            [
                leaf("100.0 * $port_connected( $root . /* x */ @m // y.z\n            . @c )"),
                leaf(one),
            ],
            xk,
            "k",
            503.0,
        ),
        (
            "pc_root_escaped_names",
            [leaf("100.0 * $port_connected($root.\\@m .\\@c )"), leaf(one)],
            xk,
            "k",
            503.0,
        ),
        (
            "pc_root_in_a_block_open",
            [placed("", &block("", connected), "0.0"), placed("", &block("", zero), "0.0")],
            open,
            "",
            403.0,
        ),
        (
            "pc_root_in_a_block_that_hides_the_port",
            [placed("", &block(hides, connected), "0.0"), placed("", &block(hides, one), "0.0")],
            xk,
            "k",
            503.0,
        ),
        (
            "pc_root_in_a_condition",
            [
                placed(
                    "",
                    "        if ($port_connected($root.@m.@c)) #keep = #keep + 100.0;\n",
                    "0.0",
                ),
                placed("", "        if (1) #keep = #keep + 100.0;\n", "0.0"),
            ],
            xk,
            "k",
            503.0,
        ),
        // The controls: the port alone and behind the name of the module. And the port at a
        // port of the module above: before, the function of that port, which is 1 too.
        ("pc_root_at_a_port_of_the_module", [leaf(connected), leaf(one)], x1, "b", 503.0),
        ("x_pc_plain_connected", [leaf("100.0 * $port_connected(@c)"), leaf(one)], x1, "b", 503.0),
        ("x_pc_plain_open", [leaf("100.0 * $port_connected(@c)"), leaf(zero)], open, "", 403.0),
        ("x_pc_mod_connected", [leaf("100.0 * $port_connected(@m.@c)"), leaf(one)], x1, "b", 503.0),
        ("x_pc_mod_open", [leaf("100.0 * $port_connected(@m.@c)"), leaf(zero)], open, "", 403.0),
    ];
    for (name, texts, top, c, g) in &ports {
        cases.push(build(name, "", [texts[0].as_str(), texts[1].as_str()], top, &["x1__"], c, *g));
    }

    // both functions under 2, 8 and 64 instances, an array of instances, and two instances
    // at one net; the port is at a net `k` of `top` (at a port of `top` the function of that
    // port would say the same)
    let both = "100.0 * $param_given($root.@m.#g) + 1000.0 * $port_connected($root.@m.@c)";
    let (both_one, both_open) = ("100.0 * 1 + 1000.0 * 1", "100.0 * 1 + 1000.0 * 0");
    for count in [2, 8, 64] {
        let insts: Vec<String> =
            (1..=count).map(|k| format!("    leaf #(.g(3.0)) x{k}(a, b, k);")).collect();
        let prefixes: Vec<String> = (1..=count).map(|k| format!("x{k}__")).collect();
        let prefixes: Vec<&str> = prefixes.iter().map(String::as_str).collect();
        cases.push(build(
            &format!("both_root_i{count}"),
            "",
            [&leaf(both), &leaf(both_one)],
            &format!("    electrical k;\n{}", insts.join("\n")),
            &prefixes,
            "k",
            1503.0 * count as f64,
        ));
    }
    let array = ["x1_0__", "x1_1__"];
    cases.push(build(
        "both_root_array",
        "",
        [&leaf(both), &leaf(both_one)],
        "    electrical k;\n    leaf #(.g(3.0)) x1[0:1](a, b, k);",
        &array,
        "k",
        3006.0,
    ));
    cases.push(build(
        "both_root_array_open",
        "",
        [&leaf(both), &leaf(both_open)],
        "    leaf #(.g(3.0)) x1[0:1](a, b);",
        &array,
        "",
        1006.0,
    ));
    cases.push(build(
        "both_root_two_at_one_net",
        "",
        [&leaf(both), &leaf(both_one)],
        "    electrical k;\n    leaf #(.g(3.0)) x1(a, b, k);\n    leaf #(.g(3.0)) x2(a, b, k);",
        &["x1__", "x2__"],
        "k",
        3006.0,
    ));

    // Two and three levels: `mid` has `h` S and the functions of its own parameter and
    // port (1000 S, 10000 S), `big` has `j` S and 100000 S of its parameter
    let between = |e: &str| {
        format!(
            "    parameter real #h = 20.0;\n<x1>\n    analog I(@p, @n) <+ (#h + {e}) * V(@p, @n);"
        )
    };
    let mid_both = "1000.0 * $param_given($root.@m.#h) + 10000.0 * $port_connected($root.@m.@c)";
    let mid_of = |e: &str, x1: &str| {
        let text = items(&between(e), Some(("mid", "", ["p", "n", "c"])));
        module("mid", "p, n, c", &text.replace("<x1>", x1))
    };
    // the items of `mid` by hand under `prefix`, with the leaf `x1` in it
    let mid_by_hand = |e: &str, prefix: &str, c: &str, h: &str, x1: &str| {
        assigned(&between(e), prefix, ["a", "b", c], ["h", "20.0", h]).replace("<x1>", x1)
    };
    let leaf_text = module("leaf", "p, n, c", &items(&leaf(both), None));
    let x1_in_mid = "    leaf #(.g(3.0)) x1(p, n, c);";
    let x1_at = |prefix: &str, c: &str, g: &str| {
        assigned(&leaf(both_one), &format!("{prefix}x1__"), ["a", "b", c], ["g", "2.0", g])
    };
    cases.push(Case::new(
        "both_root_two_levels",
        format!("{leaf_text}{}", mid_of(mid_both, x1_in_mid)),
        "    electrical k;\n    mid #(.h(7.0)) y(a, b, k);",
        &format!(
            "    electrical k;\n{}",
            mid_by_hand("1000.0 * 1 + 10000.0 * 1", "y__", "k", "7.0", &x1_at("y__", "k", "3.0"))
        ),
        Some(12510.0),
    ));
    // nothing assigned above and the port of `mid` left open: the function of its
    // parameter stays, and the port of the leaf is connected
    cases.push(Case::new(
        "both_root_two_levels_open_above",
        format!("{leaf_text}{}", mid_of(mid_both, x1_in_mid)),
        "    mid y(a, b);",
        &format!(
            "    electrical y__open__c;\n{}",
            mid_by_hand(
                "1000.0 * $param_given($root.@m.#h) + 10000.0 * 0",
                "y__",
                "y__open__c",
                "",
                &x1_at("y__", "y__open__c", "3.0")
            )
        ),
        Some(1523.0),
    ));
    // the function in the value that `mid` assigns
    cases.push(Case::new(
        "pg_root_in_a_value",
        format!(
            "{leaf_text}{}",
            mid_of("0.0", "    leaf #(.g(2.0 + $param_given($root.mid.h))) x1(p, n, c);")
        ),
        "    mid #(.h(7.0)) y(a, b, b);",
        &mid_by_hand("0.0", "y__", "b", "7.0", &x1_at("y__", "b", "2.0 + 1")),
        Some(1510.0),
    ));
    let big = "    parameter real #j = 30.0;\n<y>\n    analog I(@p, @n) <+ (#j + 100000.0 * $param_given($root.@m.#j)) * V(@p, \
               @n);";
    let big_text = items(big, Some(("big", "", ["p", "n", "c"])))
        .replace("<y>", "    mid #(.h(7.0)) y(p, n, c);");
    let big_by_hand = assigned(
        &big.replace("$param_given($root.@m.#j)", "1"),
        "z__",
        ["a", "b", "k"],
        ["j", "30.0", "9.0"],
    )
    .replace(
        "<y>",
        &mid_by_hand(
            "1000.0 * 1 + 10000.0 * 1",
            "z__y__",
            "k",
            "7.0",
            &x1_at("z__y__", "k", "3.0"),
        ),
    );
    cases.push(Case::new(
        "both_root_three_levels",
        format!(
            "{leaf_text}{}{}",
            mid_of(mid_both, x1_in_mid),
            module("big", "p, n, c", &big_text)
        ),
        "    electrical k;\n    big #(.j(9.0)) z(a, b, k);",
        &format!("    electrical k;\n{big_by_hand}"),
        Some(112519.0),
    ));

    // A block of the leaf that is named like the leaf, with the items `extra`
    let own = |extra: &str| {
        format!(
            "        begin : #leaf\n            parameter real q2 = 5.0;\n{extra}            #keep = #keep + 0.0 * q2;\n        \
             end\n"
        )
    };
    let named =
        |extra: &str, e: &str, stmt: &str| rooted_leaf(ROOTED_LB, ["", &own(extra), e, stmt]);
    // the block one level down, in a block `sb` with the statement `#keep = #keep + e`
    let nest = |e: &str| {
        format!(
            "        begin : #sb\n            begin : leaf\n                parameter real q2 = 5.0;\n            end\n            \
             #keep = #keep + {e};\n        end\n"
        )
    };
    let port_c = "            parameter real c = 8.0;\n";
    let own_g = "            parameter real #g = 6.0;\n";
    let by_ports = "        I(@p, @n) <+ 7.0 * V($root.@m.@p, $root.@m.@n);\n";
    let three = "#leaf.c + 10.0 * $root.@m.#leaf.c + 100.0 * $root.@m.#lb.q";
    let inside = "        begin : #leaf\n            parameter real q2 = 5.0;\n            #keep = #keep + #leaf.q2 + $root.@m.#g + \
                  0.0 * q2;\n        end\n";
    let same = |text: String| [text.clone(), text];
    // (the case, the leaf as it is written and by hand, the conductance)
    let blocks: Vec<(&str, [String; 2], f64)> = vec![
        // the review's two sources: errors at the compiler's text before
        ("x_block_named_leaf_root", same(named("", "$root.@m.#leaf.q2", "")), 408.0),
        ("x_block_named_leaf_root_other_block", same(named("", "$root.@m.#lb.q", "")), 407.0),
        ("bn_root_parameter", same(named("", "$root.@m.#g", "")), 406.0),
        ("bn_root_variable", same(named("", "$root.@m.#keep", "")), 803.0),
        ("bn_root_ports", same(named("", "0.0", by_ports)), 410.0),
        ("bn_root_param_given", [named("", given, ""), named("", one, "")], 503.0),
        ("bn_root_port_connected", [named("", connected, ""), named("", one, "")], 503.0),
        // the three paths of the review's sealed source, with a name of the block that is
        // spelled like the port: three errors at the compiler's text before
        ("b2_block_named_as_module", same(named(port_c, three, "")), 891.0),
        ("bn_bare_port_spelled", same(named(port_c, "#leaf.c", "")), 411.0),
        ("bn_both_root", same(named(own_g, "$root.@m.#g + 10.0 * $root.@m.#leaf.#g", "")), 466.0),
        // that of the parameter of the block, which nothing gives: 503 S before
        (
            "bn_both_param_given_bare",
            same(named(own_g, "100.0 * $param_given(#leaf.#g)", "")),
            403.0,
        ),
        (
            "bn_both_param_given_root",
            [
                named(
                    own_g,
                    "100.0 * $param_given($root.@m.#g) + 1000.0 * $param_given($root.@m.#leaf.#g)",
                    "",
                ),
                named(own_g, "100.0 * 1 + 1000.0 * $param_given($root.@m.#leaf.#g)", ""),
            ],
            503.0,
        ),
        ("bn_inside_the_block", same(rooted_leaf(ROOTED_LB, ["", inside, "0.0", ""])), 411.0),
        // the block one level down, where no path starts with its name: a refusal without
        // a place before
        (
            "bn_one_level_down_root_inside",
            same(rooted_leaf(ROOTED_LB, ["", &nest("$root.@m.#g + $root.@m.#lb.q"), "0.0", ""])),
            410.0,
        ),
        (
            "bn_one_level_down_root_outside",
            same(rooted_leaf(ROOTED_LB, ["", &nest("0.0"), "$root.@m.#lb.q", ""])),
            407.0,
        ),
        // the controls: the name of the block without `$root`
        ("x_block_named_leaf_bare", same(named("", "#leaf.q2", "")), 408.0),
        ("x_block_named_leaf_mod_other_block", same(named("", "#lb.q", "")), 407.0),
        ("bn_both_bare", same(named(own_g, "#leaf.#g", "")), 409.0),
    ];
    for (name, texts, g) in &blocks {
        cases.push(build(name, "", [texts[0].as_str(), texts[1].as_str()], x1, &["x1__"], "b", *g));
    }
    let three = named(port_c, three, "");
    for count in [2, 8, 64] {
        let insts: Vec<String> =
            (1..=count).map(|k| format!("    leaf #(.g(3.0)) x{k}(a, b, b);")).collect();
        let prefixes: Vec<String> = (1..=count).map(|k| format!("x{k}__")).collect();
        let prefixes: Vec<&str> = prefixes.iter().map(String::as_str).collect();
        let name = format!("b2_block_named_as_module_i{count}");
        let g = 891.0 * count as f64;
        cases.push(build(&name, "", [&three, &three], &insts.join("\n"), &prefixes, "b", g));
    }
    cases.push(build(
        "b2_block_named_as_module_array",
        "",
        [&three, &three],
        "    leaf #(.g(3.0)) x1[0:1](a, b, b);",
        &array,
        "b",
        1782.0,
    ));
    cases.push(Case::new(
        "b2_block_named_as_module_two_levels",
        format!("{}{}", module("leaf", "p, n, c", &items(&three, None)), mid_of("0.0", x1_in_mid)),
        "    mid y(a, b, b);",
        &mid_by_hand(
            "0.0",
            "y__",
            "b",
            "",
            &assigned(&three, "y__x1__", ["a", "b", "b"], ["g", "2.0", "3.0"]),
        ),
        Some(911.0),
    ));
    // Such a block in a module that has an instance: in `top` itself (a refusal without a
    // place before), and in a module between `top` and the leaf
    let plain = module("leaf", "p, n, c", &items(&leaf("0.0"), None));
    let x1_by_hand = assigned(&leaf("0.0"), "x1__", ["a", "b", "b"], ["g", "2.0", "3.0"]);
    let in_top: [(&str, &str, &str, f64); 3] = [
        ("bt_root_other_block", "$root.top.lb.q", "lb.q", 453.0),
        ("bt_root_block", "$root.top.top.q2", "top.q2", 408.0),
        ("bt_root_parameter", "$root.top.h", "h", 423.0),
    ];
    for (name, written, hand, g) in in_top {
        cases.push(Case::new(
            name,
            plain.clone(),
            &block_host("", "top", ["a", "b"], x1, written),
            &block_host("", "top", ["a", "b"], &x1_by_hand, hand),
            Some(g),
        ));
    }
    // `mid` is compiled by itself as well: a path of it that starts with the bare name is
    // refused there, as in `top` (below)
    let mid_with = |e: &str| {
        let mid = block_host("", "mid", ["p", "n"], "    leaf #(.g(3.0)) x1(p, n, n);", e);
        format!("{plain}{}", module("mid", "p, n", &mid))
    };
    let y_x1 = assigned(&leaf("0.0"), "y__x1__", ["a", "b", "b"], ["g", "2.0", "3.0"]);
    cases.push(Case::new(
        "bm_root_paths",
        mid_with("10.0 * $root.mid.mid.q2 + 100.0 * $root.mid.lb.q"),
        "    mid y(a, b);",
        &block_host(
            "y__",
            "mid",
            ["a", "b"],
            &y_x1,
            "10.0 * $root.twin.y__mid.q2 + 100.0 * $root.twin.y__lb.q",
        ),
        Some(5453.0),
    ));
    let mut found = Found::default();
    check_current(group, &cases, &mut found)?;

    // An instance with the name of its module, see [`local`]
    let lb_w = "parameter real q = 4.0;\nparameter real w = 9.0;\n#keep = 100.0 * q + 0.0 * w;";
    let e = |written: &'static str, hand: &'static str| {
        [["", "", written, "", ""], ["", "", hand, "", ""]]
    };
    let q = "#{i}__lb.q";
    let three = [
        "$root.@m.#lb.q + 10.0 * $root.@m.{i}.lb.q + 100.0 * {i}.lb.q",
        "$root.@m.#lb.q + 10.0 * $root.@m.#{i}__lb.q + 100.0 * #{i}__lb.q",
    ];
    // (the case, [head, block, e, stmt, own] as they are written and by hand, the
    // conductance)
    let locals: Vec<(&str, [[&str; 5]; 2], f64)> = vec![
        // the review's sources: 453 S, and 39770 S for 35170 S, before
        ("x_inst_named_bare", e("{i}.lb.q", q), 407.5),
        ("h_instance_named_three_paths", e(three[0], three[1]), 893.5),
        ("ii_word_of_the_instance_only", e("{i}.lb.w", "#{i}__lb.w"), 412.5),
        ("ii_parameter", e("{i}.g", "#{i}__g"), 406.5),
        (
            "ii_ports",
            [
                ["", "", "0.0", "        I(@p, @n) <+ 7.0 * V({i}.p, {i}.n);\n", ""],
                ["", "", "0.0", "        I(@p, @n) <+ 7.0 * V(@n, @p);\n", ""],
            ],
            396.5,
        ),
        (
            "ii_port_of_the_instance_only",
            [
                ["", "", "0.0", "        I(@p, @n) <+ 7.0 * V({i}.c, {i}.n);\n", ""],
                ["", "", "0.0", "        I(@p, @n) <+ 7.0 * V(@n, @p);\n", ""],
            ],
            396.5,
        ),
        (
            "ii_in_a_block",
            [
                [
                    "",
                    "        begin : #lc\n            #tk = #tk + {i}.lb.q;\n        end\n",
                    "0.0",
                    "",
                    "",
                ],
                [
                    "",
                    "        begin : #lc\n            #tk = #tk + #{i}__lb.q;\n        end\n",
                    "0.0",
                    "",
                    "",
                ],
            ],
            407.5,
        ),
        (
            "ii_in_the_block_of_that_name",
            [
                ["", "", "0.0", "", "#tk = 0.0 * (q + r2) + {i}.lb.q;"],
                ["", "", "0.0", "", "#tk = 0.0 * (q + r2) + #{i}__lb.q;"],
            ],
            407.5,
        ),
        (
            "ii_in_a_condition",
            [
                [
                    "",
                    "        if ({i}.lb.q > 10.0) #tk = #tk + 50.0; else #tk = #tk + 4.0;\n",
                    "0.0",
                    "",
                    "",
                ],
                [
                    "",
                    "        if (#{i}__lb.q > 10.0) #tk = #tk + 50.0; else #tk = #tk + 4.0;\n",
                    "0.0",
                    "",
                    "",
                ],
            ],
            407.5,
        ),
        (
            "ii_in_a_variable",
            [
                ["    real #v = {i}.lb.q;\n", "", "#v", "", ""],
                ["    real #v = #{i}__lb.q;\n", "", "#v", "", ""],
            ],
            407.5,
        ),
        // the value of the parameter `g` of a second instance: 404.5 S more
        (
            "ii_in_a_value",
            [
                ["<x2>{i}.lb.q</x2>\n", "", "0.0", "", ""],
                ["<x2>#{i}__lb.q</x2>\n", "", "0.0", "", ""],
            ],
            808.0,
        ),
        (
            "ii_blanks_comments_lines",
            e("{i} /* x */ . // y.z\n            lb\n            .\tq", q),
            407.5,
        ),
        ("ii_escaped_names", e("\\{i} .\\lb .\\q ", q), 407.5),
        // the controls: behind `$root` the name is the module, and the instance behind it
        ("x_inst_named_root_module", e("$root.@m.#lb.q", "$root.@m.#lb.q"), 453.5),
        ("x_inst_named_root_instance", e("$root.@m.{i}.lb.q", "$root.@m.#{i}__lb.q"), 407.5),
        ("ii_root_parameter_of_the_module", e("$root.@m.#h", "$root.@m.#h"), 423.5),
    ];
    let mut cases: Vec<Case> = Vec::new();
    for (name, texts, g) in &locals {
        // in `mid`, which `top` has an instance of, and in `top` itself
        let [leaf, written, twin] = local("mid", false, lb_w, texts, ["p", "n"], "y__");
        let modules = format!("{leaf}{}", module("mid", "p, n", &written));
        cases.push(Case::new(name, modules, "    mid y(a, b);", &twin, Some(*g)));
        let [leaf, written, twin] = local("top", false, lb_w, texts, ["a", "b"], "");
        cases.push(Case::new(&format!("{name}_top"), leaf, &written, &twin, Some(*g)));
    }
    // 2, 8 and 64 instances of `mid`, an array of two, and three levels: `big` has 1000 S
    let bare = e("{i}.lb.q", q);
    let [leaf, written, _] = local("mid", false, lb_w, &bare, ["p", "n"], "");
    let modules = format!("{leaf}{}", module("mid", "p, n", &written));
    let twins = |prefixes: &[String]| {
        let twin =
            |prefix: &String| local("mid", false, lb_w, &bare, ["p", "n"], prefix)[2].clone();
        prefixes.iter().map(twin).collect::<Vec<_>>().join("\n")
    };
    for count in [2, 8, 64] {
        let insts: Vec<String> = (1..=count).map(|k| format!("    mid y{k}(a, b);")).collect();
        let prefixes: Vec<String> = (1..=count).map(|k| format!("y{k}__")).collect();
        let name = format!("x_inst_named_bare_i{count}");
        let g = 407.5 * count as f64;
        cases.push(Case::new(
            &name,
            modules.clone(),
            &insts.join("\n"),
            &twins(&prefixes),
            Some(g),
        ));
    }
    cases.push(Case::new(
        "x_inst_named_bare_array",
        modules.clone(),
        "    mid y[0:1](a, b);",
        &twins(&["y_0__".to_owned(), "y_1__".to_owned()]),
        Some(815.0),
    ));
    let big = "    mid m(p, n);\n    analog I(p, n) <+ 1000.0 * V(p, n);";
    cases.push(Case::new(
        "x_inst_named_bare_three_levels",
        format!("{modules}{}", module("big", "p, n", big)),
        "    big z(a, b);",
        &format!("{}\n    analog I(a, b) <+ 1000.0 * V(a, b);", twins(&["z__m__".to_owned()])),
        Some(1407.5),
    ));
    // An array of instances with the name of the module: an element by its index, and the
    // name alone, which no instance has (the block of the module); both right before
    let elements = [
        ("ii_array_element", e("{i}[0].lb.q", "#{i}_0__lb.q"), 811.0),
        ("ii_array_name_alone", e("{i}.lb.q", "#lb.q"), 857.0),
    ];
    for (name, texts, g) in &elements {
        let [leaf, written, twin] = local("mid", true, lb_w, texts, ["p", "n"], "y__");
        let modules = format!("{leaf}{}", module("mid", "p, n", &written));
        cases.push(Case::new(name, modules, "    mid y(a, b);", &twin, Some(*g)));
    }
    // A name that the block `lb` of the module and that of the instance both declare, and
    // that is spelled like a parameter which the module above assigns: that of the instance
    let lb_g = "parameter real q = 4.0;\nparameter real #g = 6.0;\n#keep = 100.0 * q + 0.0 * #g;";
    let own = "parameter real #g = 0.25;\n#tk = 0.0 * (q + r2 + #g);";
    let texts = [
        ["    parameter real #g = 1.0;\n", "", "{i}.lb.g", "", own],
        ["    parameter real #g = 1.0;\n", "", "#{i}__lb.#{i}__g", "", own],
    ];
    let [leaf, written, twin] = local("mid", false, lb_g, &texts, ["p", "n"], "y__");
    cases.push(Case::new(
        "ii_word_given_in_both",
        format!("{leaf}{}", module("mid", "p, n", &written)),
        "    mid #(.g(5.0)) y(a, b);",
        &twin.replacen("real y__g = 1.0;", "real y__g = 5.0;", 1),
        Some(409.5),
    ));
    // `$param_given` of the parameter of such a module behind `$root`: 403.5 S before
    let texts = e("1000.0 * $param_given($root.@m.#h)", "1000.0 * 1");
    let [leaf, written, twin] = local("mid", false, lb_w, &texts, ["p", "n"], "y__");
    cases.push(Case::new(
        "ii_root_param_given",
        format!("{leaf}{}", module("mid", "p, n", &written)),
        "    mid #(.h(7.0)) y(a, b);",
        &twin.replacen("real y__h = 20.0;", "real y__h = 7.0;", 1),
        Some(1403.5),
    ));
    check_current(group, &cases, &mut found)?;

    // A bit of a bus port of the instance by that name, in a module that has a bus port of
    // the same name: the bus `u` of the module, and behind `$root` the port of the module
    let bus = |path: &str| {
        format!(
            "module leaf(p, n, d);\n    inout p, n;\n    inout [0:1] d;\n    electrical p, n;\n    electrical [0:1] d;\n    analog \
             begin\n        I(p, n) <+ 3.0 * V(p, n);\n        I(d[0], n) <+ 0.5 * V(d[0], n);\n        I(d[1], n) <+ 0.25 * V(d[1], \
             n);\n    end\nendmodule\nmodule mid(p, n, d);\n    inout p, n;\n    inout [0:1] d;\n    electrical p, n;\n    electrical \
             [0:1] d;\n    electrical [0:1] u;\n    leaf mid(p, n, u);\n    analog begin\n        I(p, n) <+ 7.0 * V({path}, n);\n        \
             I(d[0], n) <+ 0.125 * V(d[0], n);\n        I(d[1], n) <+ 2.0 * V(d[1], n);\n    end\nendmodule\n"
        )
    };
    let bus_by_hand = |net: &str| {
        format!(
            "    electrical [0:1] w;\n    electrical [0:1] y__u;\n    analog begin\n        I(a, b) <+ 3.0 * V(a, b);\n        \
             I(y__u[0], b) <+ 0.5 * V(y__u[0], b);\n        I(y__u[1], b) <+ 0.25 * V(y__u[1], b);\n    end\n    analog begin\n        \
             I(a, b) <+ 7.0 * V({net}, b);\n        I(w[0], b) <+ 0.125 * V(w[0], b);\n        I(w[1], b) <+ 2.0 * V(w[1], b);\n    \
             end"
        )
    };
    let top = "    electrical [0:1] w;\n    mid y(a, b, w);";
    let buses = [
        Case::new("ii_bit_of_a_bus_port", bus("mid.d[1]"), top, &bus_by_hand("y__u[1]"), None),
        // the control: the port of the module
        Case::new(
            "ii_root_bit_of_a_bus_port",
            bus("$root.mid.d[1]"),
            top,
            &bus_by_hand("w[1]"),
            None,
        ),
    ];
    check(group, &buses, &mut found)?;

    // A name behind the instance that only the module has is one error of the file as it
    // is written, at the path, as it was: the name is the instance. And what every path
    // into an instance is: a variable, the argument of the two functions, the declaration
    // of a parameter.
    let into = |function: &str| {
        format!(
            "the argument of {function} leads into the instance 'mid': the function says how the module itself was instantiated"
        )
    };
    // (the case, [head, block, e, stmt, own], the path, the message)
    let errors: Vec<(&str, [&str; 5], &str, String)> = vec![
        (
            "ii_parameter_of_the_module_only",
            ["", "", "{i}.h", "", ""],
            "mid.h",
            "'h' was not found in 'mid'".to_owned(),
        ),
        (
            "ii_variable_of_the_module_only",
            ["", "", "{i}.tk", "", ""],
            "mid.tk",
            "'tk' was not found in 'mid'".to_owned(),
        ),
        (
            "ii_block_of_the_module_only",
            ["", "", "{i}.lb2.r", "", ""],
            "mid.lb2.r",
            "'lb2' was not found in 'mid'".to_owned(),
        ),
        (
            "ii_word_of_the_block_of_the_module_only",
            ["", "", "{i}.lb.r2", "", ""],
            "mid.lb.r2",
            "'r2' was not found in 'lb'".to_owned(),
        ),
        (
            "ii_variable_of_the_instance",
            ["", "", "{i}.keep", "", ""],
            "mid.keep",
            "variable 'keep' cannot be reached through the instance 'mid'".to_owned(),
        ),
        (
            "ii_param_given",
            ["", "", "100.0 * $param_given({i}.g)", "", ""],
            "mid.g",
            into("$param_given"),
        ),
        (
            "ii_port_connected",
            ["", "", "100.0 * $port_connected({i}.c)", "", ""],
            "mid.c",
            into("$port_connected"),
        ),
        (
            "ii_in_a_default",
            ["    parameter real #d = {i}.lb.q;\n", "", "#d", "", ""],
            "mid.lb.q",
            "the declaration of a parameter refers into the instance 'mid'".to_owned(),
        ),
    ];
    let mut wrong: Vec<Wrong> = Vec::new();
    for (name, texts, path, message) in errors {
        let [leaf, written, _] = local("mid", false, lb_w, &[texts, texts], ["p", "n"], "");
        let src = format!(
            "`include \"disciplines.vams\"\n{leaf}{}{}",
            module("mid", "p, n", &written),
            module("top", "a, b", "    mid y(a, b);")
        );
        let line =
            src.lines().position(|line| line.contains(path)).expect("the path is in the file");
        let column = src.lines().nth(line).and_then(|text| text.find(path)).unwrap_or(0) + 1;
        wrong.push((name.to_owned(), src, vec![(message, line + 1, column)]));
    }
    check_errors(group, &wrong, &mut found)?;

    // The refusal without a place, as it was, for a path that starts with the name of the
    // module where a block in a block has that name, and where a block of a module that
    // has an instance has it (`top`, `mid`)
    let nested = rooted_leaf(ROOTED_LB, ["", &nest("leaf.q2 + $root.@m.#lb.q"), "0.0", ""]);
    let nested = format!(
        "{}{}",
        module("leaf", "p, n, c", &items(&nested, None)),
        module("top", "a, b", x1)
    );
    let in_top = format!(
        "{plain}{}",
        module("top", "a, b", &block_host("", "top", ["a", "b"], x1, "top.q2"))
    );
    let in_mid = format!("{}{}", mid_with("mid.q2"), module("top", "a, b", "    mid y(a, b);"));
    let refused = [
        ("b2_nested_block_named_as_module", "leaf", nested),
        ("bt_bare", "top", in_top),
        ("bm_bare", "mid", in_mid),
    ];
    for (row, of, modules) in refused {
        let refusal = format!(
            "refused: a path of module '{of}' starts with '{of}', which is the module itself and a named block in a block of the \
             module: rename one of the two"
        );
        let src = format!("`include \"disciplines.vams\"\n{modules}");
        for (mode, (way, ..)) in MODES.iter().enumerate() {
            found.checks += 1;
            let said = compiled(&format!("{group}_{row}"), &src, mode)?.err();
            if said.as_deref() != Some(refusal.as_str()) {
                found.wrong.push(format!("{row}{way}: {said:?}, expected {refusal}"));
            }
        }
    }
    found.conclude()
}

/// The leaf of [`bus_bits_by_path`], as the review wrote it that found the form: `g` S (2)
/// from `p` to `n`, and 0.5 S and 0.25 S to `n` from the bits `first` and `last` of its bus
/// port `d`, which has the range `range`
fn bus_leaf(range: &str, [first, last]: [i32; 2]) -> String {
    format!(
        "module leafb(p, n, d);\n    inout p, n;\n    inout [{range}] d;\n    electrical p, n;\n    electrical [{range}] d;\n    \
         parameter real g = 2.0;\n    analog begin\n        I(p, n) <+ g * V(p, n);\n        I(d[{first}], n) <+ 0.5 * V(d[{first}], \
         n);\n        I(d[{last}], n) <+ 0.25 * V(d[{last}], n);\n    end\nendmodule\n"
    )
}

/// The same leaf with a loop of its own over the bits of its port, on a genvar `i`
fn bus_leaf_with_loop() -> String {
    "module leafb(p, n, d);\n    inout p, n;\n    inout [0:1] d;\n    electrical p, n;\n    electrical [0:1] d;\n    parameter real g = \
     2.0;\n    genvar i;\n    analog begin\n        I(p, n) <+ g * V(p, n);\n        for (i = 0; i < 2; i = i + 1) begin\n            \
     I(d[i], n) <+ (0.5 - 0.25 * i) * V(d[i], n);\n        end\n    end\nendmodule\n"
        .to_owned()
}

/// The items of an instance of that leaf by hand, under `prefix`: from `p` to `n` with the
/// value `g`, and with the nets `d0` and `d1` at the bits that have 0.5 S and 0.25 S
fn bus_leaf_by_hand(prefix: &str, [p, n]: [&str; 2], [d0, d1]: [&str; 2], g: &str) -> String {
    format!(
        "    parameter real {prefix}g = {g};\n    analog begin\n        I({p}, {n}) <+ {prefix}g * V({p}, {n});\n        I({d0}, {n}) \
         <+ 0.5 * V({d0}, {n});\n        I({d1}, {n}) <+ 0.25 * V({d1}, {n});\n    end"
    )
}

/// The module `name` with the ports `p` and `n` and the bus port `d` (`[0:1]`), and the
/// items `items`
fn bus_module(name: &str, [p, n]: [&str; 2], items: &str) -> String {
    format!(
        "module {name}({p}, {n}, d);\n    inout {p}, {n};\n    electrical {p}, {n};\n    inout [0:1] d;\n    electrical [0:1] \
         d;\n{}\nendmodule\n",
        items.trim_end_matches('\n')
    )
}

/// A loop of the genvar `genvar` from `from` up to `to`, which is not included, with the
/// statements `stmt`
fn bus_loop(genvar: &str, from: i32, to: i32, stmt: &str) -> String {
    format!(
        "    genvar {genvar};\n    analog begin\n        for ({genvar} = {from}; {genvar} < {to}; {genvar} = {genvar} + 1) \
         begin\n            {stmt}\n        end\n    end"
    )
}

/// The cases of [`bus_bits_by_path`], each with the entries of the Jacobian of its `top`
/// that are written by hand: the node of the row, the node of the column, and the value
#[derive(Default)]
struct BusRows {
    cases: Vec<Case>,
    by_hand: Vec<Vec<(String, String, f64)>>,
}

impl BusRows {
    fn push(&mut self, case: Case, by_hand: &[(&str, &str, f64)]) {
        self.cases.push(case);
        let owned = |&(row, column, s): &(&str, &str, f64)| (row.to_owned(), column.to_owned(), s);
        self.by_hand.push(by_hand.iter().map(owned).collect());
    }

    /// The cases as [`check`] holds them, and the entries by hand in the three ways
    fn check(&self, group: &str, found: &mut Found) -> Result<()> {
        let of_twins = check_and_keep(group, &self.cases, found)?;
        for (mode, (said, ..)) in MODES.iter().enumerate() {
            for (k, (case, by_hand)) in self.cases.iter().zip(&self.by_hand).enumerate() {
                found.checks += 1;
                // the modules of the case in this way, as they were compiled for its twin
                let libs = of_twins[mode][k].clone();
                // what does not compile is said where it is held against its twin
                let Some(top) = libs.ok().and_then(|libs| find(libs, "top")) else { continue };
                let seen = seen(top, 0, &[]);
                let at = |name: &str| seen.nodes.iter().position(|node| *node == name);
                for (row, column, s) in by_hand {
                    let entry = at(row).zip(at(column)).and_then(|(row, column)| {
                        seen.jacobian.get(row * seen.nodes.len() + column).copied().flatten()
                    });
                    let got = entry.map(|(resistive, _)| resistive);
                    if !got.is_some_and(|got| (got - s).abs() <= 1e-9 * s.abs()) {
                        found.wrong.push(format!(
                            "{}{said}: {got:?} S at ({row}, {column}) of {:?}, expected {s} S",
                            case.name, seen.nodes
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// A bit of a bus port of an instance by a path of the module above (`V(x1.d[i], b)`) is
/// the net that the bit is connected to, whatever the index is made of: an integer number,
/// a genvar of a loop, an expression of genvars (`x1.d[i + 1]`, `x1.d[1 - i]`), a constant
/// expression (`x1.d[1-1]`, `x1.d[2>>1]`). Before, only an integer number was such an
/// index, and any other one was refused without a place (`path 'x1.d': 'd' is a bus port of
/// an instance, and a path leads to one bit of it that an integer selects ('x1.d[0]')`). The
/// bit is selected as the text of the instance itself selects it (`d[i]` in its module):
/// it is the bit-select of what the port is connected to. The names of the index are names
/// of the module that the path is written in.
///
/// Since an instance that is named like the module it stands in is what that name leads
/// to, three files that compiled right before that were refused: `V(mid.d[i], n)` in
/// `mid(p, n, d)`, which hands its bus `d` to `leafb mid(p, n, d);`. They are their twins
/// again.
///
/// Rows: the four sources of the review that found it and its controls; the index a
/// genvar, an expression of genvars, constants, with parentheses, a sign, a conditional
/// operator, two genvars, a macro, blanks, comments and escaped names; the port at a whole
/// bus, at a part of a wider bus in both directions, at a bus that runs the other way, at
/// buses that start at 3 and at -1, with one net at both bits, at the bits of a bus in a
/// concatenation; ports with the ranges `[1:0]`, `[3:4]` and `[-1:0]`; the access a
/// potential, a flow, the left side of a contribution, both terminals, in a condition, in
/// the argument of a function, in a block and in the block of a loop; genvars that are
/// spelled like a genvar, a parameter and the ports of the instance and like names that
/// the compiler makes; two and three levels, from above and with `$root`; 2, 8 and 64
/// instances and an array of instances; a port whose flows the module of the instance
/// reads, and one of another discipline. What is refused as it was: the port at a
/// concatenation of other nets, at the bits of two buses, left open here or above, with
/// the flow of one bit read; an index out of the range and a parameter as the index, which
/// are errors of the file as it is written; and what a path with such an index to an
/// element of a port branch, of a vector branch, of an array parameter and of an array
/// variable was, and the two functions of a path into an instance.
pub fn bus_bits_by_path() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let group = "bus_bits_by_path";
    let leaf = bus_leaf("0:1", [0, 1]);
    // `top` reads 2 S from the first and 3 S from the second of two bits into `a`: with
    // two indices, and in a loop from `from` with one index and its factor
    let reads = |path: &str, [first, second]: [&str; 2]| {
        format!("    analog I(a, b) <+ 2.0 * V({path}[{first}], b) + 3.0 * V({path}[{second}], b);")
    };
    let looped = |from: i32, factor: &str, path: &str, index: &str| {
        bus_loop("i", from, from + 2, &format!("I(a, b) <+ ({factor}) * V({path}[{index}], b);"))
    };
    let by_hand = |[first, second]: [&str; 2]| {
        format!("    analog I(a, b) <+ 2.0 * V({first}, b) + 3.0 * V({second}, b);")
    };
    // The instance `x1` of `leaf` in `top`, which has the nets `decl`, at `actual`, and the
    // statements `stmt`. The twin has the nets `nets` at the two bits of the port, and
    // `hand` in place of the statements.
    let host = |name: &str,
                leaf: &str,
                decl: &str,
                actual: &str,
                nets: [&str; 2],
                stmt: &str,
                hand: &str| {
        let top = format!("{decl}    leafb x1(a, b, {actual});\n{stmt}");
        let own = bus_leaf_by_hand("x1__", ["a", "b"], nets, "2.0");
        Case::new(name, leaf.to_owned(), &top, &format!("{decl}{own}\n{hand}"), None)
    };
    // 2 S at the net of the first bit and 3 S at that of the second one, in the row of `a`
    let two = |[first, second]: [&'static str; 2]| match first == second {
        true => vec![("a", first, 5.0)],
        false => vec![("a", first, 2.0), ("a", second, 3.0)],
    };
    let mut rows = BusRows::default();

    // The index: (the case, the statements of `top`)
    let forms: Vec<(&str, String)> = vec![
        ("genvar", looped(0, "i + 2.0", "x1.d", "i")),
        ("constants", reads("x1.d", ["1-1", "2>>1"])),
        ("genvar_plus", looped(-1, "i + 3.0", "x1.d", "i + 1")),
        ("genvar_minus", looped(0, "3.0 - i", "x1.d", "1 - i")),
        ("parentheses_and_sign", reads("x1.d", ["(0)", "+1"])),
        ("conditional", looped(0, "i + 2.0", "x1.d", "i > 0 ? 1 : 0")),
        (
            "blanks_comments_lines",
            looped(0, "i + 2.0", "x1 . /* c */ d // e.f[9]\n                ", " /* [ */ i "),
        ),
        ("escaped_names", looped(0, "i + 2.0", "\\x1 .\\d ", "i")),
        ("behind_the_module", looped(0, "i + 2.0", "top.x1.d", "i")),
        ("behind_root", looped(0, "i + 2.0", "$root.top.x1.d", "i")),
    ];
    // What the port is connected to: (the case, the nets of `top`, the connection, the nets
    // at the bits 0 and 1 of the port)
    let at: [(&str, &str, &str, [&'static str; 2]); 10] = [
        ("whole_bus", "    electrical [0:1] w;\n", "w", ["w[0]", "w[1]"]),
        ("part_of_a_bus", "    electrical [0:7] e;\n", "e[2:3]", ["e[2]", "e[3]"]),
        ("part_against_its_bus", "    electrical [0:7] e;\n", "e[3:2]", ["e[3]", "e[2]"]),
        ("bus_the_other_way", "    electrical [1:0] r;\n", "r", ["r[1]", "r[0]"]),
        ("part_of_a_bus_the_other_way", "    electrical [7:0] r;\n", "r[5:4]", ["r[5]", "r[4]"]),
        ("bus_from_3", "    electrical [3:4] s;\n", "s", ["s[3]", "s[4]"]),
        ("bus_from_minus_1", "    electrical [-1:0] m;\n", "m", ["m[-1]", "m[0]"]),
        ("one_net", "    electrical k1;\n", "{k1, k1}", ["k1", "k1"]),
        ("bits_in_order", "    electrical [0:1] w;\n", "{w[0], w[1]}", ["w[0]", "w[1]"]),
        ("bits_crossed", "    electrical [0:1] w;\n", "{w[1], w[0]}", ["w[1]", "w[0]"]),
    ];
    for (k, (place, decl, actual, nets)) in at.iter().enumerate() {
        // every index at a whole bus; a genvar and constants at each connection; the
        // expressions of genvars where the bit of the bus is not the bit of the port
        let count = match k {
            0 => forms.len(),
            1 | 3 => 4,
            _ => 2,
        };
        for (form, stmt) in &forms[..count] {
            let name = format!("{place}_{form}");
            rows.push(host(&name, &leaf, decl, actual, *nets, stmt, &by_hand(*nets)), &two(*nets));
        }
    }
    let (w, w_nets) = (at[0].1, at[0].3);
    // two genvars, and a macro
    let nested = "    genvar i, j;\n    analog begin\n        for (i = 0; i < 2; i = i + 1) begin\n            for (j = 0; j < 1; j = \
                  j + 1) begin\n                I(a, b) <+ (i + 2.0) * V(x1.d[i + j], b);\n            end\n        end\n    end";
    rows.push(host("two_genvars", &leaf, w, "w", w_nets, nested, &by_hand(w_nets)), &two(w_nets));
    let with_macro = format!("`define ONE 1\n{leaf}");
    let stmt = reads("x1.d", ["`ONE - 1", "2 * `ONE - 1"]);
    rows.push(host("macros", &with_macro, w, "w", w_nets, &stmt, &by_hand(w_nets)), &two(w_nets));

    // The range of the port: (the case, the leaf, the nets of `top`, the connection, the
    // nets at the bits with 0.5 S and with 0.25 S, the statements of `top`)
    let (down, from_3, below) =
        (bus_leaf("1:0", [0, 1]), bus_leaf("3:4", [3, 4]), bus_leaf("-1:0", [-1, 0]));
    let s = "    electrical [3:4] s;\n";
    let ranges: Vec<(&str, &String, &str, &str, [&'static str; 2], String)> = vec![
        ("port_1_0_genvar", &down, w, "w", ["w[1]", "w[0]"], looped(0, "i + 2.0", "x1.d", "i")),
        ("port_1_0_constants", &down, w, "w", ["w[1]", "w[0]"], reads("x1.d", ["1-1", "2>>1"])),
        ("port_3_4_genvar", &from_3, s, "s", ["s[3]", "s[4]"], looped(3, "i - 1.0", "x1.d", "i")),
        (
            "port_3_4_genvar_plus",
            &from_3,
            s,
            "s",
            ["s[3]", "s[4]"],
            looped(0, "i + 2.0", "x1.d", "i + 3"),
        ),
        ("port_3_4_constants", &from_3, s, "s", ["s[3]", "s[4]"], reads("x1.d", ["4-1", "2<<1"])),
        ("port_3_4_at_0_1_genvar", &from_3, w, "w", w_nets, looped(3, "i - 1.0", "x1.d", "i")),
        ("port_3_4_at_0_1_constants", &from_3, w, "w", w_nets, reads("x1.d", ["4-1", "2<<1"])),
        ("port_minus_1_0_genvar", &below, w, "w", w_nets, looped(-1, "i + 3.0", "x1.d", "i")),
        ("port_minus_1_0_constants", &below, w, "w", w_nets, reads("x1.d", ["0-1", "1-1"])),
    ];
    for (name, leaf, decl, actual, nets, stmt) in &ranges {
        rows.push(host(name, leaf, decl, actual, *nets, stmt, &by_hand(*nets)), &two(*nets));
    }

    // The access: (the case, the statements of `top`, the same by hand, the entries)
    let half = "    analog function real half;\n        input x;\n        real x;\n        half = 0.5 * x;\n    endfunction\n";
    let in_loop = |stmt: &str| bus_loop("i", 0, 2, stmt);
    let analog =
        |stmts: &str| format!("    analog begin\n{}\n    end", indent(&[stmts], "        "));
    let accesses: Vec<(&str, String, String, Vec<(&str, &str, f64)>)> = vec![
        (
            "flow",
            in_loop("I(a, b) <+ (i + 2.0) * I(x1.d[i], b);"),
            "    analog I(a, b) <+ 2.0 * I(w[0], b) + 3.0 * I(w[1], b);".to_owned(),
            vec![("a", "flow(w[0],b)", 2.0), ("a", "flow(w[1],b)", 3.0)],
        ),
        // the control of the names of those unknowns: integer numbers
        (
            "flow_integers",
            "    analog I(a, b) <+ 2.0 * I(x1.d[0], b) + 3.0 * I(x1.d[1], b);".to_owned(),
            "    analog I(a, b) <+ 2.0 * I(w[0], b) + 3.0 * I(w[1], b);".to_owned(),
            vec![("a", "flow(w[0],b)", 2.0), ("a", "flow(w[1],b)", 3.0)],
        ),
        (
            "contribution",
            in_loop("I(x1.d[i], b) <+ (7.0 + 2.0 * i) * V(a, b);"),
            analog("I(w[0], b) <+ 7.0 * V(a, b);\nI(w[1], b) <+ 9.0 * V(a, b);"),
            vec![("w[0]", "a", 7.0), ("w[1]", "a", 9.0)],
        ),
        (
            "both_terminals",
            "    analog I(a, b) <+ 4.0 * V(x1.d[1-1], x1.d[2>>1]);".to_owned(),
            "    analog I(a, b) <+ 4.0 * V(w[0], w[1]);".to_owned(),
            vec![("a", "w[0]", 4.0), ("a", "w[1]", -4.0)],
        ),
        (
            "condition",
            in_loop(
                "if (V(x1.d[i], b) > 100.0)\n                I(a, b) <+ 1000.0 * V(a, b);\n            else\n                I(a, b) <+ (i \
                 + 2.0) * V(x1.d[i], b);",
            ),
            analog(
                "if (V(w[0], b) > 100.0)\n    I(a, b) <+ 1000.0 * V(a, b);\nelse\n    I(a, b) <+ 2.0 * V(w[0], b);\nif (V(w[1], b) > \
                 100.0)\n    I(a, b) <+ 1000.0 * V(a, b);\nelse\n    I(a, b) <+ 3.0 * V(w[1], b);",
            ),
            two(w_nets),
        ),
        (
            "argument_of_a_function",
            format!("{half}{}", in_loop("I(a, b) <+ (i + 2.0) * half(V(x1.d[i], b));")),
            format!("{half}    analog I(a, b) <+ 2.0 * half(V(w[0], b)) + 3.0 * half(V(w[1], b));"),
            vec![("a", "w[0]", 1.0), ("a", "w[1]", 1.5)],
        ),
        (
            "block",
            "    genvar i;\n    analog begin : blk\n        real t;\n        t = 10.0;\n        for (i = 0; i < 2; i = i + 1) \
             begin\n            I(a, b) <+ t * (i + 2.0) * V(x1.d[i], b);\n        end\n    end"
                .to_owned(),
            "    analog begin : blk\n        real t;\n        t = 10.0;\n        I(a, b) <+ t * 2.0 * V(w[0], b) + t * 3.0 * V(w[1], \
             b);\n    end"
                .to_owned(),
            vec![("a", "w[0]", 20.0), ("a", "w[1]", 30.0)],
        ),
        (
            "block_of_a_loop",
            "    genvar i;\n    analog begin\n        for (i = 0; i < 2; i = i + 1) begin : gl\n            I(a, b) <+ (i + 2.0) * \
             V(x1.d[i], b);\n        end\n    end"
                .to_owned(),
            by_hand(w_nets),
            two(w_nets),
        ),
    ];
    for (name, stmt, hand, entries) in &accesses {
        rows.push(host(name, &leaf, w, "w", w_nets, stmt, hand), entries);
    }

    // The names of the index are names of the module of the path: a genvar that is spelled
    // like the genvar of the leaf, like its parameter, like its ports, and like names that
    // the compiler makes; the leaf has a loop of its own on `i`
    let own_loop = bus_leaf_with_loop();
    let (e, e_nets) = (at[1].1, at[1].3);
    for genvar in ["i", "g", "d", "p", "x1__d", "h0"] {
        let stmt = format!("I(a, b) <+ ({genvar} + 2.0) * V(x1.d[{genvar}], b);");
        let stmt = bus_loop(genvar, 0, 2, &stmt);
        let name = format!("genvar_named_{genvar}");
        rows.push(host(&name, &own_loop, w, "w", w_nets, &stmt, &by_hand(w_nets)), &two(w_nets));
        let name = format!("genvar_named_{genvar}_at_a_part");
        let case = host(&name, &own_loop, e, "e[2:3]", e_nets, &stmt, &by_hand(e_nets));
        rows.push(case, &two(e_nets));
    }

    // Two and three levels. `mid` has the bus `w` and reads the bits of its leaf; `big` has
    // a `mid` and reads the same bits from above; so does `top`. Each has a genvar `i`.
    let read_in =
        |path: &str| bus_loop("i", 0, 2, &format!("I(p, n) <+ (i + 2.0) * V({path}[i], n);"));
    let mid = module(
        "mid",
        "p, n",
        &format!("    electrical [0:1] w;\n    leafb x1(p, n, w);\n{}", read_in("x1.d")),
    );
    // the items of `mid` by hand under `prefix`, with `times` readers of the two bits
    let mid_by_hand = |prefix: &str, times: usize| {
        let nets = [format!("{prefix}w[0]"), format!("{prefix}w[1]")];
        let nets = [nets[0].as_str(), nets[1].as_str()];
        let own = bus_leaf_by_hand(&format!("{prefix}x1__"), ["a", "b"], nets, "2.0");
        let readers = vec![by_hand(nets); times].join("\n");
        format!("    electrical [0:1] {prefix}w;\n{own}\n{readers}")
    };
    rows.push(
        Case::new(
            "two_levels",
            format!("{own_loop}{mid}"),
            "    mid y(a, b);",
            &mid_by_hand("y__", 1),
            None,
        ),
        &[("a", "y__w[0]", 2.0), ("a", "y__w[1]", 3.0)],
    );
    rows.push(
        Case::new(
            "two_levels_from_above",
            format!("{own_loop}{mid}"),
            &format!("    mid y(a, b);\n{}", looped(0, "i + 2.0", "y.x1.d", "i")),
            &mid_by_hand("y__", 2),
            None,
        ),
        &[("a", "y__w[0]", 4.0), ("a", "y__w[1]", 6.0)],
    );
    let big = module("big", "p, n", &format!("    mid m(p, n);\n{}", read_in("m.x1.d")));
    rows.push(
        Case::new(
            "three_levels",
            format!("{own_loop}{mid}{big}"),
            "    big z(a, b);",
            &mid_by_hand("z__m__", 2),
            None,
        ),
        &[("a", "z__m__w[0]", 4.0), ("a", "z__m__w[1]", 6.0)],
    );
    // `mid` hands its own bus port to its leaf, and `top` connects it to a part of a bus
    let handing =
        bus_module("mid", ["p", "n"], &format!("    leafb x1(p, n, d);\n{}", read_in("x1.d")));
    let own = bus_leaf_by_hand("y__x1__", ["a", "b"], e_nets, "2.0");
    rows.push(
        Case::new(
            "two_levels_port_of_the_module",
            format!("{own_loop}{handing}"),
            &format!("{e}    mid y(a, b, e[2:3]);"),
            &format!("{e}{own}\n{}", by_hand(e_nets)),
            None,
        ),
        &two(e_nets),
    );

    // An instance that is named like the module it stands in: the four sources of the
    // review and its controls. `mid(p, n, d)` hands its bus to the instance, with `g` 3.
    let straight = |inst: &str, body: &str| {
        let items = format!(
            "    genvar i;\n    leafb #(.g(3.0)) {inst}(p, n, d);\n    analog begin\n{body}\n    end"
        );
        bus_module("mid", ["p", "n"], &items)
    };
    let under_genvar = |path: &str| {
        format!(
            "        for (i = 0; i < 2; i = i + 1) begin\n            I(p, n) <+ (i + 2.0) * V({path}[i], n);\n        end"
        )
    };
    let v = "    electrical [0:1] v;\n";
    let v_nets = ["v[0]", "v[1]"];
    let three = [("a", "a", 3.0), ("a", "v[0]", 2.0), ("a", "v[1]", 3.0)];
    let computed = "        I(p, n) <+ 2.0 * V(mid.d[1-1], n) + 3.0 * V(mid.d[2>>1], n);";
    let integers = "        I(p, n) <+ 2.0 * V(mid.d[0], n) + 3.0 * V(mid.d[1], n);";
    // (the case, the name of the instance, the statements of `mid`)
    let sources: [(&str, &str, String); 5] = [
        ("v5_straight_bus_genvar_index", "mid", under_genvar("mid.d")),
        ("v5_straight_bus_computed_index", "mid", computed.to_owned()),
        // the controls: an integer number, the module behind `$root`, another name
        ("v5_straight_bus_integer_index", "mid", integers.to_owned()),
        ("v5_straight_bus_genvar_index_root_module", "mid", under_genvar("$root.mid.d")),
        ("v5_asrec_other_instance_genvar_index", "x1", under_genvar("x1.d")),
    ];
    for (name, inst, body) in &sources {
        let own = bus_leaf_by_hand(&format!("y__{inst}__"), ["a", "b"], v_nets, "3.0");
        let case = Case::new(
            name,
            format!("{leaf}{}", straight(inst, body)),
            &format!("{v}    mid y(a, b, v);"),
            &format!("{v}{own}\n{}", by_hand(v_nets)),
            None,
        );
        rows.push(case, &three);
    }
    // in `top(a, b, d)` itself
    let in_top = format!(
        "    genvar i;\n    leafb #(.g(3.0)) top(a, b, d);\n    analog begin\n{}\n    end",
        under_genvar("top.d").replace("(p, n)", "(a, b)").replace(", n)", ", b)")
    );
    let by_hand_in_top = format!(
        "{}\n{}",
        bus_leaf_by_hand("top__", ["a", "b"], ["d[0]", "d[1]"], "3.0"),
        by_hand(["d[0]", "d[1]"])
    );
    let whole = format!(
        "`include \"disciplines.vams\"\n{leaf}{}{}",
        bus_module("top", ["a", "b"], &in_top),
        bus_module("twin", ["a", "b"], &by_hand_in_top)
    );
    let mut case = Case::new("v5_straight_bus_genvar_index_in_top", String::new(), "", "", None);
    case.whole = Some(whole);
    rows.push(case, &[("a", "a", 3.0), ("a", "d[0]", 2.0), ("a", "d[1]", 3.0)]);
    // only the instance has the bus: 2 S from each bit
    let only = module(
        "mid",
        "p, n",
        "    electrical [0:1] w;\n    genvar i;\n    leafb #(.g(3.0)) mid(p, n, w);\n    analog begin\n        for (i = 0; i < 2; i = i + \
         1) begin\n            I(p, n) <+ 2.0 * V(mid.d[i], n); // HERE\n        end\n    end",
    );
    let own = bus_leaf_by_hand("y__mid__", ["a", "b"], ["y__w[0]", "y__w[1]"], "3.0");
    rows.push(
        Case::new(
            "d_refused_genvar_index_of_bus_port_of_instance",
            format!("{leaf}{only}"),
            "    mid y(a, b);",
            &format!(
                "    electrical [0:1] y__w;\n{own}\n    analog I(a, b) <+ 2.0 * V(y__w[0], b) + 2.0 * V(y__w[1], b);"
            ),
            None,
        ),
        &[("a", "a", 3.0), ("a", "y__w[0]", 2.0), ("a", "y__w[1]", 2.0)],
    );
    // The module and the instance both have a bus port `d`, at two buses: the name alone is
    // the instance (the bus `u` of the module), and behind `$root` it is the module
    let both = |path: &str| {
        let items = format!(
            "    electrical [0:1] u;\n    leafb mid(p, n, u);\n    genvar i;\n    analog begin\n{}\n        I(d[0], n) <+ 0.125 * \
             V(d[0], n);\n        I(d[1], n) <+ 2.0 * V(d[1], n);\n    end",
            under_genvar(path)
        );
        format!("{leaf}{}", bus_module("mid", ["p", "n"], &items))
    };
    let both_by_hand = |nets: [&str; 2]| {
        format!(
            "{w}    electrical [0:1] y__u;\n{}\n{}\n    analog begin\n        I(w[0], b) <+ 0.125 * V(w[0], b);\n        I(w[1], b) <+ \
             2.0 * V(w[1], b);\n    end",
            bus_leaf_by_hand("y__mid__", ["a", "b"], ["y__u[0]", "y__u[1]"], "2.0"),
            by_hand(nets)
        )
    };
    let top = format!("{w}    mid y(a, b, w);");
    rows.push(
        Case::new(
            "named_as_its_module_bit_of_the_instance",
            both("mid.d"),
            &top,
            &both_by_hand(["y__u[0]", "y__u[1]"]),
            None,
        ),
        &[("a", "y__u[0]", 2.0), ("a", "y__u[1]", 3.0)],
    );
    rows.push(
        Case::new(
            "named_as_its_module_root_bit_of_the_module",
            both("$root.mid.d"),
            &top,
            &both_by_hand(w_nets),
            None,
        ),
        &two(w_nets),
    );

    // 2, 8 and 64 instances at the parts of one bus, and an array of instances
    for count in [2, 8, 64] {
        let decl = format!("    electrical [0:{}] e;\n", 2 * count - 1);
        let nets: Vec<[String; 2]> =
            (0..count).map(|k| [format!("e[{}]", 2 * k), format!("e[{}]", 2 * k + 1)]).collect();
        let insts: Vec<String> = (0..count)
            .map(|k| format!("    leafb x{}(a, b, e[{}:{}]);", k + 1, 2 * k, 2 * k + 1))
            .collect();
        let stmts: Vec<String> =
            (0..count).map(|k| format!("I(a, b) <+ (i + 2.0) * V(x{}.d[i], b);", k + 1)).collect();
        let twin: Vec<String> = (0..count)
            .map(|k| {
                let nets = [nets[k][0].as_str(), nets[k][1].as_str()];
                let own = bus_leaf_by_hand(&format!("x{}__", k + 1), ["a", "b"], nets, "2.0");
                format!("{own}\n{}", by_hand(nets))
            })
            .collect();
        let case = Case::new(
            &format!("instances_{count}"),
            leaf.clone(),
            &format!(
                "{decl}{}\n{}",
                insts.join("\n"),
                bus_loop("i", 0, 2, &stmts.join("\n            "))
            ),
            &format!("{decl}{}", twin.join("\n")),
            None,
        );
        let last = &nets[count - 1];
        let entries = [
            ("a", "a", 2.0 * count as f64),
            ("a", "e[0]", 2.0),
            ("a", "e[1]", 3.0),
            ("a", last[0].as_str(), 2.0),
            ("a", last[1].as_str(), 3.0),
        ];
        rows.push(case, &entries);
    }
    let elements = format!(
        "{w}    leafb x1[0:1](a, b, w);\n{}",
        in_loop("I(a, b) <+ (i + 2.0) * V(x1[1].d[i], b);\n            I(a, b) <+ 10.0 * V(x1[0].d[1 - i], b);")
    );
    let elements_by_hand = format!(
        "{w}{}\n{}\n{}\n    analog I(a, b) <+ 10.0 * V(w[1], b) + 10.0 * V(w[0], b);",
        bus_leaf_by_hand("x1_0__", ["a", "b"], w_nets, "2.0"),
        bus_leaf_by_hand("x1_1__", ["a", "b"], w_nets, "2.0"),
        by_hand(w_nets)
    );
    rows.push(
        Case::new("array_of_instances", leaf.clone(), &elements, &elements_by_hand, None),
        &[("a", "w[0]", 12.0), ("a", "w[1]", 13.0)],
    );

    // The port is a bus of the instance. The module of the instance reads the flow of both
    // bits: the path is the net outside, also for a contribution from above, whose flow does
    // not enter the instance. And a port at a bus of another discipline, whose twin is the
    // same module with integer numbers as the index.
    let flows = "module leafb(p, n, d);\n    inout p, n;\n    inout [0:1] d;\n    electrical p, n;\n    electrical [0:1] d;\n    genvar \
                 k;\n    analog begin\n        I(p, n) <+ 2.0 * V(p, n);\n        I(d[0], n) <+ 0.5 * V(d[0], n);\n        I(d[1], n) <+ \
                 0.25 * V(d[1], n);\n        for (k = 0; k < 2; k = k + 1) begin\n            I(p, n) <+ (10.0 + 90.0 * k) * \
                 I(<d[k]>);\n        end\n    end\nendmodule\n";
    let flows_by_hand = "    electrical [0:1] x1__d;\n    branch (w[0], x1__d[0]) x1__flow__d__0;\n    branch (w[1], x1__d[1]) \
                         x1__flow__d__1;\n    analog V(x1__flow__d__0) <+ 0;\n    analog V(x1__flow__d__1) <+ 0;\n    analog \
                         begin\n        I(a, b) <+ 2.0 * V(a, b);\n        I(x1__d[0], b) <+ 0.5 * V(x1__d[0], b);\n        I(x1__d[1], \
                         b) <+ 0.25 * V(x1__d[1], b);\n        I(a, b) <+ 10.0 * I(x1__flow__d__0) + 100.0 * I(x1__flow__d__1);\n    \
                         end";
    let x1 = format!("{w}    leafb x1(a, b, w);");
    rows.push(
        Case::new(
            "flows_read_potential",
            flows.to_owned(),
            &format!("{x1}\n{}", looped(0, "i + 2.0", "x1.d", "i")),
            &format!("{w}{flows_by_hand}\n{}", by_hand(w_nets)),
            None,
        ),
        &[("a", "w[0]", 2.0), ("a", "w[1]", 3.0), ("a", "flow(x1__flow__d__0)", 10.0)],
    );
    rows.push(
        Case::new(
            "flows_read_contribution",
            flows.to_owned(),
            &format!("{x1}\n{}", in_loop("I(x1.d[i], b) <+ (7.0 + 2.0 * i) * V(a, b);")),
            &format!(
                "{w}{flows_by_hand}\n{}",
                analog("I(w[0], b) <+ 7.0 * V(a, b);\nI(w[1], b) <+ 9.0 * V(a, b);")
            ),
            None,
        ),
        &[("w[0]", "a", 7.0), ("w[1]", "a", 9.0), ("a", "flow(x1__flow__d__1)", 100.0)],
    );
    let other = "    voltage [0:1] v;\n    leafb x1(a, b, v);";
    rows.push(
        Case::new(
            "another_discipline",
            leaf.clone(),
            &format!("{other}\n{}", looped(0, "i + 2.0", "x1.d", "i")),
            &format!("{other}\n{}", reads("x1.d", ["0", "1"])),
            None,
        ),
        // the simulator has one node for a bit of the bus of the instance and its net
        &[("a", "v[0]", 2.0), ("a", "v[1]", 3.0)],
    );

    // What stays as it was, with a twin: an element of a vector branch and of an array
    // parameter of the instance under a genvar
    let kept = "module leafb(p, n, d);\n    inout p, n;\n    inout [0:1] d;\n    electrical p, n;\n    electrical [0:1] d;\n    branch (d, \
                n) br;\n    parameter real arr[0:1] = '{1.0, 2.0};\n    analog begin\n        I(p, n) <+ 2.0 * V(p, n);\n        I(br[0]) \
                <+ 0.5 * V(br[0]);\n        I(br[1]) <+ 0.25 * V(br[1]);\n    end\nendmodule\n";
    let kept_by_hand = "    branch (w, b) x1__br;\n    parameter real x1__arr[0:1] = '{1.0, 2.0};\n    analog begin\n        I(a, b) <+ \
                        2.0 * V(a, b);\n        I(x1__br[0]) <+ 0.5 * V(x1__br[0]);\n        I(x1__br[1]) <+ 0.25 * V(x1__br[1]);\n    \
                        end";
    rows.push(
        Case::new(
            "kept_vector_branch_genvar",
            kept.to_owned(),
            &format!("{x1}\n{}", in_loop("I(a, b) <+ (i + 2.0) * V(x1.br[i]);")),
            &format!(
                "{w}{kept_by_hand}\n    analog I(a, b) <+ 2.0 * V(x1__br[0]) + 3.0 * V(x1__br[1]);"
            ),
            None,
        ),
        &two(w_nets),
    );
    rows.push(
        Case::new(
            "kept_array_parameter_genvar",
            kept.to_owned(),
            &format!("{x1}\n{}", in_loop("I(a, b) <+ x1.arr[i] * V(a, b);")),
            &format!(
                "{w}{kept_by_hand}\n    analog I(a, b) <+ (x1__arr[0] + x1__arr[1]) * V(a, b);"
            ),
            None,
        ),
        &[("a", "a", 5.0)],
    );
    let mut found = Found::default();
    rows.check(group, &mut found)?;

    // Refused where the instances are flattened, without a place, as it was: the bits of
    // the port are not the bits of one bus and not one net, or an element of the branch of
    // a bus port. (the case, the modules, the items of `top`, the message, how often)
    let of_bit = |path: &str| {
        format!(
            "path '{path}': 'd' is a bus port of an instance, and a path leads to one bit of it that an integer selects ('{path}[0]')"
        )
    };
    let of_element = "path 'x1.pd': 'pd' is the branch of a bus port of an instance, and a path leads to one element of it that an \
                      integer selects ('x1.pd[0]')";
    let genvar = looped(0, "i + 2.0", "x1.d", "i");
    let constants = reads("x1.d", ["1-1", "2>>1"]);
    let one_flow = flows.replace(
        "        for (k = 0; k < 2; k = k + 1) begin\n            I(p, n) <+ (10.0 + 90.0 * k) * I(<d[k]>);\n        end\n",
        "        I(p, n) <+ 10.0 * I(<d[0]>);\n",
    );
    let port_branch =
        kept.replace("    branch (d, n) br;\n", "    branch (d, n) br;\n    branch (<d>) pd;\n");
    let nets = "    electrical k1, k2;\n    leafb x1(a, b, {k1, k2});";
    let buses = "    electrical [0:1] w, u;\n    leafb x1(a, b, {w[0], u[1]});";
    let open = "    leafb x1(a, b);";
    let open_above = format!("{leaf}{handing}");
    let refusals: Vec<(&str, String, String, String, usize)> = vec![
        ("refused_other_nets_genvar", leaf.clone(), format!("{nets}\n{genvar}"), of_bit("x1.d"), 1),
        (
            "refused_other_nets_constants",
            leaf.clone(),
            format!("{nets}\n{constants}"),
            of_bit("x1.d"),
            2,
        ),
        ("refused_two_buses_genvar", leaf.clone(), format!("{buses}\n{genvar}"), of_bit("x1.d"), 1),
        (
            "refused_two_buses_constants",
            leaf.clone(),
            format!("{buses}\n{constants}"),
            of_bit("x1.d"),
            2,
        ),
        ("refused_open_genvar", leaf.clone(), format!("{open}\n{genvar}"), of_bit("x1.d"), 1),
        ("refused_open_constants", leaf.clone(), format!("{open}\n{constants}"), of_bit("x1.d"), 2),
        ("refused_open_above", open_above, "    mid y(a, b);".to_owned(), of_bit("x1.d"), 1),
        ("refused_one_flow_read", one_flow, format!("{x1}\n{genvar}"), of_bit("x1.d"), 1),
        (
            "kept_port_branch_genvar",
            port_branch.clone(),
            format!("{x1}\n{}", in_loop("I(a, b) <+ (i + 2.0) * I(x1.pd[i]);")),
            of_element.to_owned(),
            1,
        ),
        (
            "kept_port_branch_constant",
            port_branch.clone(),
            format!("{x1}\n    analog I(a, b) <+ 5.0 * I(x1.pd[1-1]);"),
            of_element.to_owned(),
            1,
        ),
    ];
    for (name, modules, top, message, times) in &refusals {
        let refusal = format!("refused: {}", vec![message.as_str(); *times].join("\nerror: "));
        let src = format!("`include \"disciplines.vams\"\n{modules}{}", module("top", "a, b", top));
        for (mode, (way, ..)) in MODES.iter().enumerate() {
            found.checks += 1;
            let said = compiled(&format!("{group}_{name}"), &src, mode)?.err();
            if said.as_deref() != Some(refusal.as_str()) {
                found.wrong.push(format!("{name}{way}: {said:?}, expected {refusal}"));
            }
        }
    }

    // One error of the file as it is written, at the path, as it was: an index out of the
    // range of the port, a parameter as the index, an element of an array variable, and the
    // two functions. (the case, the modules, the items of `top`, the path, the message)
    let constant = "bus bit-select index must be a constant";
    let into = |function: &str| {
        format!("the argument of {function} leads into the instance 'x1': the function says how the module itself was instantiated")
    };
    let x1_at_part = format!("{e}    leafb x1(a, b, e[2:3]);");
    let q = "    parameter integer q = 1;\n";
    let with_variable =
        kept.replace("    branch (d, n) br;\n", "    branch (d, n) br;\n    real z[0:1];\n");
    let errors: Vec<(&str, &str, String, &str, String)> = vec![
        (
            "out_of_range_genvar",
            leaf.as_str(),
            format!("{x1}\n{}", bus_loop("i", 0, 3, "I(a, b) <+ (i + 2.0) * V(x1.d[i], b);")),
            "x1.d[i]",
            "'d[2]' was not found in 'x1'".to_owned(),
        ),
        (
            "out_of_range_genvar_at_a_part",
            leaf.as_str(),
            format!(
                "{x1_at_part}\n{}",
                bus_loop("i", 0, 3, "I(a, b) <+ (i + 2.0) * V(x1.d[i], b);")
            ),
            "x1.d[i]",
            "'d[2]' was not found in 'x1'".to_owned(),
        ),
        (
            "out_of_range_constant_at_a_part",
            leaf.as_str(),
            format!("{x1_at_part}\n    analog I(a, b) <+ 5.0 * V(x1.d[1+1], b);"),
            "x1.d[1+1]",
            "'d[2]' was not found in 'x1'".to_owned(),
        ),
        (
            "out_of_range_below_at_a_part",
            leaf.as_str(),
            format!("{x1_at_part}\n    analog I(a, b) <+ 5.0 * V(x1.d[0-1], b);"),
            "x1.d[0-1]",
            "'d[-1]' was not found in 'x1'".to_owned(),
        ),
        (
            "parameter_as_the_index",
            leaf.as_str(),
            format!("{q}{x1}\n    analog I(a, b) <+ 5.0 * V(x1.d[q], b);"),
            "x1.d[q]",
            constant.to_owned(),
        ),
        (
            "kept_array_parameter_parameter",
            kept,
            format!("{q}{x1}\n    analog I(a, b) <+ x1.arr[q] * V(a, b);"),
            "x1.arr[q]",
            constant.to_owned(),
        ),
        (
            "kept_array_variable",
            with_variable.as_str(),
            format!("{x1}\n    analog I(a, b) <+ x1.z[1] * V(a, b);"),
            "x1.z[1]",
            "variable 'z[1]' cannot be reached through the instance 'x1'".to_owned(),
        ),
        (
            "kept_port_connected",
            leaf.as_str(),
            format!("{x1}\n    analog I(a, b) <+ 5.0 * $port_connected(x1.d[0]) * V(a, b);"),
            "x1.d[0]",
            into("$port_connected"),
        ),
        (
            "kept_param_given",
            leaf.as_str(),
            format!("{x1}\n    analog I(a, b) <+ 5.0 * $param_given(x1.g) * V(a, b);"),
            "x1.g",
            into("$param_given"),
        ),
    ];
    let mut wrong: Vec<Wrong> = Vec::new();
    for (name, modules, top, path, message) in errors {
        let src =
            format!("`include \"disciplines.vams\"\n{modules}{}", module("top", "a, b", &top));
        let line =
            src.lines().position(|line| line.contains(path)).expect("the path is in the file");
        let column = src.lines().nth(line).and_then(|text| text.find(path)).unwrap_or(0) + 1;
        wrong.push((name.to_owned(), src, vec![(message, line + 1, column)]));
    }
    check_errors(group, &wrong, &mut found)?;
    found.conclude()
}

/// `mid.d[i]` in a module `mid` that has an instance named `mid` is the bit of that
/// instance, whatever the bus port `d` of the module itself is connected to above: "The
/// ambiguity is resolved by giving priority to the local scope and thereby preventing access
/// to the top-level path." (Verilog-AMS 2023, 6.2.1) Before, the path was taken for a select
/// of the port of the module where that port was at nets that are no bus or was left open,
/// and refused without a place with the message of such a select (`bus port 'd' of instance
/// 'y' (module 'mid') is ... and 'd[i]' selects a bit of it with an index that is not an
/// integer literal`), which the file did not have.
///
/// Rows: the index a genvar and constants; the port of the module at other nets, at the
/// bits of two buses and left open; behind `$root` and the module; `mid` twice, 8 and 64
/// times and as an array; three levels. Controls that are as they were: integer numbers; the
/// port at a bus and at one net; the bits of the instance crossed and a part of the bus of
/// the module; the message where the module does select its own port (`d[i]`,
/// `$root.mid.d[i]`, `mid.d[i]` where no instance has that name), once; and an index out of
/// the range, in the text of the instance itself and by the path, which is one error of the
/// file as it is written.
pub fn bus_bits_named_as_module() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let group = "bus_bits_named_as_module";
    let leaf = bus_leaf("0:1", [0, 1]);
    // `mid(p, n, d)` with the bus `w` and the instance `inst` of the leaf at it, with `g` 3
    let mid = |inst: &str, body: &str| {
        let items = format!(
            "    genvar i;\n    electrical [0:1] w;\n    leafb #(.g(3.0)) {inst}(p, n, w);\n    analog begin\n{body}\n    end"
        );
        bus_module("mid", ["p", "n"], &items)
    };
    let under_genvar = |to: i32, terms: &str| {
        format!(
            "        for (i = 0; i < {to}; i = i + 1) begin\n            I(p, n) <+ {terms};\n        end"
        )
    };
    // `top` by hand: the nets `decl`; for each instance of `mid`, by its prefix, its bus `w`,
    // its leaf, and what `mid` reads from the two bits of `w`; and the statements `more`
    let flat = |decl: &str, prefixes: &[String], reads: [&str; 2], more: &str| {
        let buses: Vec<String> =
            prefixes.iter().map(|prefix| format!("    electrical [0:1] {prefix}w;")).collect();
        let bodies: Vec<String> = prefixes
            .iter()
            .map(|prefix| {
                let nets = [format!("{prefix}w[0]"), format!("{prefix}w[1]")];
                let nets = [nets[0].as_str(), nets[1].as_str()];
                let own = bus_leaf_by_hand(&format!("{prefix}mid__"), ["a", "b"], nets, "3.0");
                format!(
                    "{own}\n    analog I(a, b) <+ {} * V({}, b) + {} * V({}, b);",
                    reads[0], nets[0], reads[1], nets[1]
                )
            })
            .collect();
        format!("{decl}{}\n{}{more}", buses.join("\n"), bodies.join("\n"))
    };
    let y = ["y__".to_owned()];
    let genvar = mid("mid", &under_genvar(2, "(i + 2.0) * V(mid.d[i], n)"));
    let constants =
        mid("mid", "        I(p, n) <+ 10.0 * V(mid.d[1-1], n) + 11.0 * V(mid.d[2>>1], n);");
    let behind_root = mid("mid", &under_genvar(2, "(i + 2.0) * V($root.mid.mid.d[i], n)"));
    let outer = "module outer(p, n, o);\n    inout p, n;\n    electrical p, n;\n    inout [0:1] o;\n    electrical [0:1] o;\n    mid y(p, \
                 n, o);\nendmodule\n";
    let k = "    electrical k, k2;\n";
    let at_nets = format!("{k}    mid y(a, b, {{k, k2}});");
    let open = "    mid y(a, b);";
    let open_nets = "    electrical y__open__d_0_, y__open__d_1_;\n";
    let mut rows = BusRows::default();

    // The port `d` of the module at nets that are no bus, or left open, and the path into
    // the instance: (the case, the modules, the items of `top`, the same by hand, the entries)
    let two = [("a", "a", 3.0), ("a", "y__w[0]", 2.0), ("a", "y__w[1]", 3.0)];
    let ten = [("a", "a", 3.0), ("a", "y__w[0]", 10.0), ("a", "y__w[1]", 11.0)];
    let buses = "    electrical [0:1] v, u;\n";
    let twice = "    electrical [0:1] v;\n    electrical k, k2;\n";
    let forms: Vec<(&str, String, String, String, Vec<(&str, &str, f64)>)> = vec![
        (
            "genvar_other_nets",
            format!("{leaf}{genvar}"),
            at_nets.clone(),
            flat(k, &y, ["2.0", "3.0"], ""),
            two.to_vec(),
        ),
        (
            "genvar_open",
            format!("{leaf}{genvar}"),
            open.to_owned(),
            flat(open_nets, &y, ["2.0", "3.0"], ""),
            two.to_vec(),
        ),
        (
            "twice_bus_and_other_nets",
            format!("{leaf}{genvar}"),
            format!("{twice}    mid y1(a, b, v);\n    mid y2(a, b, {{k, k2}});"),
            flat(twice, &["y1__".to_owned(), "y2__".to_owned()], ["2.0", "3.0"], ""),
            vec![
                ("a", "a", 6.0),
                ("a", "y1__w[0]", 2.0),
                ("a", "y1__w[1]", 3.0),
                ("a", "y2__w[0]", 2.0),
                ("a", "y2__w[1]", 3.0),
            ],
        ),
        (
            "constants_other_nets",
            format!("{leaf}{constants}"),
            at_nets.clone(),
            flat(k, &y, ["10.0", "11.0"], ""),
            ten.to_vec(),
        ),
        (
            "root_instance_other_nets",
            format!("{leaf}{behind_root}"),
            at_nets.clone(),
            flat(k, &y, ["2.0", "3.0"], ""),
            two.to_vec(),
        ),
        (
            "three_levels_other_nets",
            format!("{leaf}{genvar}{outer}"),
            format!("{k}    outer z(a, b, {{k, k2}});"),
            flat(k, &["z__y__".to_owned()], ["2.0", "3.0"], ""),
            vec![("a", "a", 3.0), ("a", "z__y__w[0]", 2.0), ("a", "z__y__w[1]", 3.0)],
        ),
        (
            "constants_open",
            format!("{leaf}{constants}"),
            open.to_owned(),
            flat(open_nets, &y, ["10.0", "11.0"], ""),
            ten.to_vec(),
        ),
        (
            "genvar_bits_of_two_buses",
            format!("{leaf}{genvar}"),
            format!("{buses}    mid y(a, b, {{v[0], u[1]}});"),
            flat(buses, &y, ["2.0", "3.0"], ""),
            two.to_vec(),
        ),
    ];
    for (name, modules, top, twin, entries) in &forms {
        rows.push(Case::new(name, modules.clone(), top, twin, None), entries);
    }
    // 8 and 64 instances of `mid`, each with its port at the two nets, and an array of them
    for count in [8, 64] {
        let insts: Vec<String> =
            (1..=count).map(|n| format!("    mid y{n}(a, b, {{k, k2}});")).collect();
        let prefixes: Vec<String> = (1..=count).map(|n| format!("y{n}__")).collect();
        let last = [format!("y{count}__w[0]"), format!("y{count}__w[1]")];
        let entries = [
            ("a", "a", 3.0 * count as f64),
            ("a", "y1__w[0]", 2.0),
            ("a", "y1__w[1]", 3.0),
            ("a", last[0].as_str(), 2.0),
            ("a", last[1].as_str(), 3.0),
        ];
        let case = Case::new(
            &format!("instances_{count}_other_nets"),
            format!("{leaf}{genvar}"),
            &format!("{k}{}", insts.join("\n")),
            &flat(k, &prefixes, ["2.0", "3.0"], ""),
            None,
        );
        rows.push(case, &entries);
    }
    rows.push(
        Case::new(
            "array_of_instances_other_nets",
            format!("{leaf}{genvar}"),
            &format!("{k}    mid y[0:1](a, b, {{k, k2}});"),
            &flat(k, &["y_0__".to_owned(), "y_1__".to_owned()], ["2.0", "3.0"], ""),
            None,
        ),
        &[
            ("a", "a", 6.0),
            ("a", "y_0__w[0]", 2.0),
            ("a", "y_0__w[1]", 3.0),
            ("a", "y_1__w[0]", 2.0),
            ("a", "y_1__w[1]", 3.0),
        ],
    );

    // What was right and stays: integer numbers with the port at other nets; the port at
    // a bus and at one net, with the module's own bits beside those of the instance
    let integers = mid(
        "mid",
        "        I(p, n) <+ 2.0 * V(mid.d[0], n) + 3.0 * V(mid.d[1], n) + 100.0 * V(d[0], n);",
    );
    let another = mid(
        "mid",
        &under_genvar(
            2,
            "(i + 2.0) * V(mid.d[i], n) + (i + 20.0) * V($root.mid.d[i], n) + (i + 200.0) * V($root.mid.mid.d[i], n)",
        ),
    );
    let both = mid("mid", &under_genvar(2, "(i + 2.0) * V(mid.d[i], n) + (i + 20.0) * V(d[i], n)"));
    let v = "    electrical [0:1] v;\n";
    let one = "    electrical k;\n";
    rows.push(
        Case::new(
            "integers_other_nets",
            format!("{leaf}{integers}"),
            &at_nets,
            &flat(k, &y, ["2.0", "3.0"], "\n    analog I(a, b) <+ 100.0 * V(k, b);"),
            None,
        ),
        &[("a", "a", 3.0), ("a", "y__w[0]", 2.0), ("a", "y__w[1]", 3.0), ("a", "k", 100.0)],
    );
    rows.push(
        Case::new(
            "another_bus",
            format!("{leaf}{another}"),
            &format!("{v}    mid y(a, b, v);"),
            &flat(
                v,
                &y,
                ["202.0", "204.0"],
                "\n    analog I(a, b) <+ 20.0 * V(v[0], b) + 21.0 * V(v[1], b);",
            ),
            None,
        ),
        &[
            ("a", "a", 3.0),
            ("a", "y__w[0]", 202.0),
            ("a", "y__w[1]", 204.0),
            ("a", "v[0]", 20.0),
            ("a", "v[1]", 21.0),
        ],
    );
    rows.push(
        Case::new(
            "one_net",
            format!("{leaf}{both}"),
            &format!("{one}    mid y(a, b, {{k, k}});"),
            &flat(one, &y, ["2.0", "3.0"], "\n    analog I(a, b) <+ 41.0 * V(k, b);"),
            None,
        ),
        &[("a", "a", 3.0), ("a", "y__w[0]", 2.0), ("a", "y__w[1]", 3.0), ("a", "k", 41.0)],
    );
    // The bits of the instance are those of the module crossed, and a part of its bus
    let handing = |range: &str, actual: &str, body: &str| {
        let items = format!(
            "    genvar i;\n    leafb #(.g(3.0)) mid(p, n, {actual});\n    analog begin\n{body}\n    end"
        );
        bus_module("mid", ["p", "n"], &items).replace("[0:1] d", &format!("[{range}] d"))
    };
    let crossed = handing(
        "0:1",
        "{d[1], d[0]}",
        &under_genvar(2, "(i + 2.0) * V(mid.d[i], n) + (10.0 * i + 20.0) * V($root.mid.d[i], n)"),
    );
    rows.push(
        Case::new(
            "bits_crossed",
            format!("{leaf}{crossed}"),
            &format!("{v}    mid y(a, b, v);"),
            &format!(
                "{v}{}\n    analog I(a, b) <+ 23.0 * V(v[0], b) + 32.0 * V(v[1], b);",
                bus_leaf_by_hand("y__mid__", ["a", "b"], ["v[1]", "v[0]"], "3.0")
            ),
            None,
        ),
        &[("a", "a", 3.0), ("a", "v[0]", 23.0), ("a", "v[1]", 32.0)],
    );
    let part = handing(
        "0:3",
        "d[1:2]",
        &under_genvar(
            2,
            "(i + 2.0) * V(mid.d[i], n) + (i + 20.0) * V($root.mid.d[i], n) + (i + 200.0) * V(d[i + 2], n)",
        ),
    );
    let e = "    electrical [0:7] e;\n";
    let at_part = format!("{e}    mid y(a, b, e[4:7]);");
    rows.push(
        Case::new(
            "part_of_own_bus",
            format!("{leaf}{part}"),
            &at_part,
            &format!(
                "{e}{}\n    analog I(a, b) <+ 20.0 * V(e[4], b) + 23.0 * V(e[5], b) + 203.0 * V(e[6], b) + 201.0 * V(e[7], b);",
                bus_leaf_by_hand("y__mid__", ["a", "b"], ["e[5]", "e[6]"], "3.0")
            ),
            None,
        ),
        &[
            ("a", "a", 3.0),
            ("a", "e[4]", 20.0),
            ("a", "e[5]", 23.0),
            ("a", "e[6]", 203.0),
            ("a", "e[7]", 201.0),
        ],
    );
    let mut found = Found::default();
    rows.check(group, &mut found)?;

    // Refused where the instances are flattened, without a place, with the message of a
    // select of the port of the module, once: the module does select its own port there.
    // (the case, the modules, the items of `top`, the message)
    let said = |connected: &str, select: &str| {
        format!(
            "bus port 'd' of instance 'y' (module 'mid') is {connected} and '{select}' selects a bit of it with an index that is not \
             an integer literal: connect the port to a bus or to a net"
        )
    };
    let nets =
        "connected to nets that are not the bits of one bus in their order, here or further up,";
    let left_open = "left open, here or further up,";
    let own = mid("mid", &under_genvar(2, "(i + 20.0) * V(d[i], n)"));
    let own_constant = mid("mid", "        I(p, n) <+ 20.0 * V(d[1-1], n);");
    let root_module = mid("mid", &under_genvar(2, "(i + 20.0) * V($root.mid.d[i], n)"));
    let other_name = mid("x1", &under_genvar(2, "(i + 20.0) * V(mid.d[i], n)"));
    let refusals: Vec<(&str, &String, &str, String)> = vec![
        ("own_genvar_other_nets", &own, &at_nets, said(nets, "d[i]")),
        ("own_genvar_open", &own, open, said(left_open, "d[i]")),
        ("own_constant_other_nets", &own_constant, &at_nets, said(nets, "d[1-1]")),
        ("root_module_genvar_other_nets", &root_module, &at_nets, said(nets, "d[i]")),
        ("root_module_genvar_open", &root_module, open, said(left_open, "d[i]")),
        ("both_own_and_instance_other_nets", &both, &at_nets, said(nets, "d[i]")),
        ("module_in_front_other_name_other_nets", &other_name, &at_nets, said(nets, "d[i]")),
    ];
    for (name, modules, top, message) in &refusals {
        let refusal = format!("refused: {message}");
        let src =
            format!("`include \"disciplines.vams\"\n{leaf}{modules}{}", module("top", "a, b", top));
        for (mode, (way, ..)) in MODES.iter().enumerate() {
            found.checks += 1;
            let said = compiled(&format!("{group}_{name}"), &src, mode)?.err();
            if said.as_deref() != Some(refusal.as_str()) {
                found.wrong.push(format!("{name}{way}: {said:?}, expected {refusal}"));
            }
        }
    }

    // One error of the file as it is written: an index out of the range in the text of the
    // instance itself, and by a path into the instance that is named like its module, whose
    // module has the bit. (the case, the modules, the items of `top`, the select, the message)
    let past = "    end\nendmodule\n";
    let own_loop = leaf.replace("    analog begin\n", "    genvar i;\n    analog begin\n").replace(
        past,
        &format!(
            "        for (i = 0; i < 3; i = i + 1) begin\n            I(p, n) <+ (5.0 + i) * V(d[i], n);\n        end\n{past}"
        ),
    );
    let own_sum = leaf.replace(past, &format!("        I(p, n) <+ 5.0 * V(d[1+1], n);\n{past}"));
    let x1_at_part = format!("{e}    leafb #(.g(3.0)) x1(a, b, e[2:3]);");
    let part_past = handing("0:3", "d[1:2]", &under_genvar(3, "(i + 2.0) * V(mid.d[i], n)"));
    let part_sum = handing("0:3", "d[1:2]", "        I(p, n) <+ 7.0 * V(mid.d[1+1], n);");
    let crossed_past =
        handing("0:3", "{d[1], d[0]}", &under_genvar(3, "(i + 2.0) * V(mid.d[i], n)"));
    let range = "bus bit-select index out of range";
    let no_bit = "'d[2]' was not found in 'mid'";
    let errors: Vec<(&str, String, &String, &str, &str)> = vec![
        ("own_text_out_of_range_genvar", own_loop, &x1_at_part, "d[i]", range),
        ("own_text_out_of_range_constant", own_sum, &x1_at_part, "d[1+1]", range),
        (
            "named_as_module_out_of_range_genvar",
            format!("{leaf}{part_past}"),
            &at_part,
            "mid.d[i]",
            no_bit,
        ),
        (
            "named_as_module_out_of_range_constant",
            format!("{leaf}{part_sum}"),
            &at_part,
            "mid.d[1+1]",
            no_bit,
        ),
        (
            "named_as_module_crossed_out_of_range",
            format!("{leaf}{crossed_past}"),
            &at_part,
            "mid.d[i]",
            no_bit,
        ),
    ];
    let mut wrong: Vec<Wrong> = Vec::new();
    for (name, modules, top, select, message) in errors {
        let src = format!("`include \"disciplines.vams\"\n{modules}{}", module("top", "a, b", top));
        let line =
            src.lines().position(|line| line.contains(select)).expect("the select is in the file");
        let column = src.lines().nth(line).and_then(|text| text.find(select)).unwrap_or(0) + 1;
        wrong.push((name.to_owned(), src, vec![(message.to_owned(), line + 1, column)]));
    }
    check_errors(group, &wrong, &mut found)?;
    found.conclude()
}

/// More of [`bus_bits_named_as_module`], with the sources of the review of that cure as it
/// wrote them: its leaf has 0.5 S and 0.25 S from the bits of its port to `p`, and `mid` has
/// 7 S and 9 S from the bits of its own port to `n`, which say where those bits are.
///
/// A path behind the name of the instance to another item of it that is spelled like a bus
/// port of the module is that item: a bus that the instance declares (`mid.w[i]`), an
/// element of its vector branch (`V(mid.d[i])`), an element of its array parameter
/// (`mid.d[i] * V(p, n)`). Before, each was refused without a place with the message of a
/// select of the port of the module alone (`bus port 'w' of instance 'y' (module 'mid') is
/// ... and 'w[i]' selects a bit of it with an index that is not an integer literal`), which
/// the file did not have.
///
/// Rows: those three; the bit of the instance as the left side of a contribution, as both
/// nets of an access, and with its flow in a potential contribution; the port of the module
/// at other nets at the level between. Controls that are as they were: an array of
/// instances `mid[0:1]` in `mid` is no instance `mid`, and `mid.d[i]` is the port of the
/// module there: its bits where it is at a bus, and the message, once, where it is at other
/// nets.
pub fn bus_bits_named_as_module_more() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let group = "bus_bits_named_as_module_more";
    let leaf = bus_leaf("0:1", [0, 1]).replace("], n)", "], p)");
    // `mid(p, n, <port>)` with the items `items`, the statement `stmt` under its genvar, and
    // 7 S and 9 S from the bits of its port to `n`
    let mid = |port: &str, items: &str, stmt: &str| {
        format!(
            "module mid(p, n, {port});\n    inout p, n;\n    inout [0:1] {port};\n    electrical p, n;\n    electrical [0:1] \
             {port};\n{items}\n    analog begin\n        for (i = 0; i < 2; i = i + 1) begin\n            {stmt}\n        end\n        \
             I({port}[0], n) <+ 7.0 * V({port}[0], n);\n        I({port}[1], n) <+ 9.0 * V({port}[1], n);\n    end\nendmodule\n"
        )
    };
    // The leaf, and `mid(p, n, d)` with a bus `w` and the instance `inst` of the leaf at it
    let at_w = |inst: &str, stmt: &str| {
        let items = format!(
            "    electrical [0:1] w;\n    genvar i;\n    leafb #(.g(3.0)) {inst}(p, n, w);"
        );
        format!("{leaf}{}", mid("d", &items, stmt))
    };
    // A leaf `name(p, n)` that has no bus port, with the items `items`, and `mid` with the
    // port `port` and the instantiation `inst` of that leaf
    let no_port = |name: &str, items: &str, inst: &str, port: &str, stmt: &str| {
        let leaf = module(name, "p, n", items);
        format!("{leaf}{}", mid(port, &format!("    genvar i;\n    {inst}"), stmt))
    };
    // `top` by hand: the nets `decl` and the bus `at`; the leaf `prefix` with its bits at
    // that bus; the two statements that `mid` has under its genvar; and 7 S and 9 S to `b`
    // from the nets `d0` and `d1`, which the bits of the port of `mid` are
    let flat = |decl: &str, prefix: &str, at: &str, [s0, s1]: [&str; 2], [d0, d1]: [&str; 2]| {
        format!(
            "{decl}    electrical [0:1] {at};\n    parameter real {prefix}g = 3.0;\n    analog begin\n        I(a, b) <+ {prefix}g * \
             V(a, b);\n        I({at}[0], a) <+ 0.5 * V({at}[0], a);\n        I({at}[1], a) <+ 0.25 * V({at}[1], a);\n        \
             {s0};\n        {s1};\n        I({d0}, b) <+ 7.0 * V({d0}, b);\n        I({d1}, b) <+ 9.0 * V({d1}, b);\n    end"
        )
    };
    let k = "    electrical k, k2;\n";
    let v = "    electrical [0:1] v;\n";
    let at_nets = format!("{k}    mid y(a, b, {{k, k2}});");
    let own = "        I(k, b) <+ 7.0 * V(k, b);\n        I(k2, b) <+ 9.0 * V(k2, b);\n    end";
    let genvar = "I(p, n) <+ (i + 2.0) * V(mid.d[i], n);";
    let outer = "module outer(p, n, d);\n    inout p, n;\n    inout [0:1] d;\n    electrical p, n;\n    electrical [0:1] d;\n    \
                 electrical h;\n    mid y(p, n, {h, d[0]});\nendmodule\n";

    // (the case, the modules, the items of `top`, the same by hand, the entries)
    let forms: Vec<(&str, String, String, String, Vec<(&str, &str, f64)>)> = vec![
        // Another item of the instance that is spelled like the bus port of the module: a
        // bus `w` that the leaf declares, with 0.5 S and 0.25 S from its bits to `p`
        (
            "bus_of_the_instance",
            no_port(
                "leafw",
                "    electrical [0:1] w;\n    parameter real g = 2.0;\n    analog begin\n        I(p, n) <+ g * V(p, n);\n        \
                 I(w[0], p) <+ 0.5 * V(w[0], p);\n        I(w[1], p) <+ 0.25 * V(w[1], p);\n    end",
                "leafw #(.g(3.0)) mid(p, n);",
                "w",
                "I(p, n) <+ (i + 2.0) * V(mid.w[i], n);",
            ),
            at_nets.clone(),
            flat(
                k,
                "y__mid__",
                "y__mid__w",
                ["I(a, b) <+ 2.0 * V(y__mid__w[0], b)", "I(a, b) <+ 3.0 * V(y__mid__w[1], b)"],
                ["k", "k2"],
            ),
            vec![
                ("a", "a", 3.75),
                ("a", "y__mid__w[0]", 1.5),
                ("a", "y__mid__w[1]", 2.75),
                ("b", "y__mid__w[0]", -2.0),
                ("b", "y__mid__w[1]", -3.0),
                ("k", "k", 7.0),
                ("k2", "k2", 9.0),
            ],
        ),
        // an element of its vector branch `d`, which goes from the bits of its bus `m` to
        // `n` (0.5 S and 0.25 S); 1 S goes from `p` to each bit
        (
            "vector_branch_of_the_instance",
            no_port(
                "leafv",
                "    electrical [0:1] m;\n    parameter real g = 2.0;\n    branch (m, n) d;\n    analog begin\n        I(p, n) <+ g * \
                 V(p, n);\n        I(p, m[0]) <+ 1.0 * V(p, m[0]);\n        I(p, m[1]) <+ 1.0 * V(p, m[1]);\n        I(d[0]) <+ 0.5 * \
                 V(d[0]);\n        I(d[1]) <+ 0.25 * V(d[1]);\n    end",
                "leafv #(.g(3.0)) mid(p, n);",
                "d",
                "I(p, n) <+ (i + 2.0) * V(mid.d[i]);",
            ),
            at_nets.clone(),
            format!(
                "{k}    electrical [0:1] y__mid__m;\n    parameter real y__mid__g = 3.0;\n    analog begin\n        I(a, b) <+ y__mid__g \
                 * V(a, b);\n        I(a, y__mid__m[0]) <+ 1.0 * V(a, y__mid__m[0]);\n        I(a, y__mid__m[1]) <+ 1.0 * V(a, \
                 y__mid__m[1]);\n        I(y__mid__m[0], b) <+ 0.5 * V(y__mid__m[0], b);\n        I(y__mid__m[1], b) <+ 0.25 * \
                 V(y__mid__m[1], b);\n        I(a, b) <+ 2.0 * V(y__mid__m[0], b);\n        I(a, b) <+ 3.0 * V(y__mid__m[1], b);\n{own}"
            ),
            vec![
                ("a", "a", 5.0),
                ("a", "y__mid__m[0]", 1.0),
                ("a", "y__mid__m[1]", 2.0),
                ("b", "y__mid__m[0]", -2.5),
                ("b", "y__mid__m[1]", -3.25),
                ("k", "k", 7.0),
                ("k2", "k2", 9.0),
            ],
        ),
        // an element of its array parameter `d` (2 and 3): 5 S of the leaf, and 2 S and 3 S
        (
            "array_parameter_of_the_instance",
            no_port(
                "leafarr",
                "    parameter real d[0:1] = '{2.0, 3.0};\n    analog begin\n        I(p, n) <+ (d[0] + d[1]) * V(p, n);\n    end",
                "leafarr mid(p, n);",
                "d",
                "I(p, n) <+ mid.d[i] * V(p, n);",
            ),
            at_nets.clone(),
            format!(
                "{k}    parameter real y__mid__d[0:1] = '{{2.0, 3.0}};\n    analog begin\n        I(a, b) <+ (y__mid__d[0] + \
                 y__mid__d[1]) * V(a, b);\n        I(a, b) <+ y__mid__d[0] * V(a, b);\n        I(a, b) <+ y__mid__d[1] * V(a, b);\n{own}"
            ),
            vec![
                ("a", "a", 10.0),
                ("a", "b", -10.0),
                ("b", "b", 26.0),
                ("k", "k", 7.0),
                ("k2", "k2", 9.0),
            ],
        ),
        // The bit of the instance by the path: the left side of a contribution, with the
        // port of `mid` connected by name
        (
            "contribution_other_nets",
            at_w("mid", "I(mid.d[i], n) <+ (i + 2.0) * V(mid.d[i], n);"),
            format!("{k}    mid y(.p(a), .n(b), .d({{k, k2}}));"),
            flat(
                k,
                "y__mid__",
                "y__w",
                ["I(y__w[0], b) <+ 2.0 * V(y__w[0], b)", "I(y__w[1], b) <+ 3.0 * V(y__w[1], b)"],
                ["k", "k2"],
            ),
            vec![
                ("a", "a", 3.75),
                ("y__w[0]", "y__w[0]", 2.5),
                ("y__w[1]", "y__w[1]", 3.25),
                ("b", "y__w[0]", -2.0),
                ("b", "y__w[1]", -3.0),
                ("k", "k", 7.0),
                ("k2", "k2", 9.0),
            ],
        ),
        // both nets of an access, with the port of `mid` left open
        (
            "both_nets_open",
            at_w("mid", "I(p, n) <+ (i + 2.0) * V(mid.d[i], mid.d[1 - i]);"),
            "    mid y(a, b);".to_owned(),
            flat(
                "    electrical y__open__d_0_, y__open__d_1_;\n",
                "y__mid__",
                "y__w",
                ["I(a, b) <+ 2.0 * V(y__w[0], y__w[1])", "I(a, b) <+ 3.0 * V(y__w[1], y__w[0])"],
                ["y__open__d_0_", "y__open__d_1_"],
            ),
            vec![
                ("a", "a", 3.75),
                ("a", "y__w[0]", -1.5),
                ("a", "y__w[1]", 0.75),
                ("b", "y__w[0]", 1.0),
                ("b", "y__w[1]", -1.0),
                ("y__open__d_0_", "y__open__d_0_", 7.0),
                ("y__open__d_1_", "y__open__d_1_", 9.0),
            ],
        ),
        // its flow in a potential contribution: 0.5 Ohm and 1 Ohm from the bits to `b` (2 S
        // and 1 S), with the flows as unknowns, each with its potential minus what it has
        (
            "flow_other_nets",
            at_w("mid", "V(mid.d[i], n) <+ (i + 1.0) * 0.5 * I(mid.d[i], n);"),
            at_nets.clone(),
            flat(
                k,
                "y__mid__",
                "y__w",
                ["V(y__w[0], b) <+ 0.5 * I(y__w[0], b)", "V(y__w[1], b) <+ 1.0 * I(y__w[1], b)"],
                ["k", "k2"],
            ),
            vec![
                ("a", "a", 3.75),
                ("y__w[0]", "flow(y__w[0],b)", 1.0),
                ("flow(y__w[0],b)", "y__w[0]", -1.0),
                ("flow(y__w[0],b)", "flow(y__w[0],b)", 0.5),
                ("y__w[1]", "flow(y__w[1],b)", 1.0),
                ("flow(y__w[1],b)", "y__w[1]", -1.0),
                ("flow(y__w[1],b)", "flow(y__w[1],b)", 1.0),
                ("k", "k", 7.0),
                ("k2", "k2", 9.0),
            ],
        ),
        // The port of `mid` at other nets at the level between: a net of `outer` and a bit
        // of its bus port
        (
            "other_nets_between",
            format!("{}{outer}", at_w("mid", genvar)),
            format!("{v}    outer z(a, b, v);"),
            flat(
                &format!("{v}    electrical z__h;\n"),
                "z__y__mid__",
                "z__y__w",
                ["I(a, b) <+ 2.0 * V(z__y__w[0], b)", "I(a, b) <+ 3.0 * V(z__y__w[1], b)"],
                ["z__h", "v[0]"],
            ),
            vec![
                ("a", "a", 3.75),
                ("a", "z__y__w[0]", 1.5),
                ("a", "z__y__w[1]", 2.75),
                ("b", "z__y__w[0]", -2.0),
                ("b", "z__y__w[1]", -3.0),
                ("z__h", "z__h", 7.0),
                ("v[0]", "v[0]", 9.0),
            ],
        ),
        // An array of instances `mid[0:1]` is no instance `mid`: the bits of the port of the
        // module itself, which is at a bus; both leaves are at `w`
        (
            "array_named_as_module_at_a_bus",
            at_w("mid[0:1]", genvar),
            format!("{v}    mid y(a, b, v);"),
            format!(
                "{v}    electrical [0:1] y__w;\n    parameter real y__mid_0__g = 3.0;\n    parameter real y__mid_1__g = 3.0;\n    analog \
                 begin\n        I(a, b) <+ y__mid_0__g * V(a, b);\n        I(y__w[0], a) <+ 0.5 * V(y__w[0], a);\n        I(y__w[1], a) \
                 <+ 0.25 * V(y__w[1], a);\n        I(a, b) <+ y__mid_1__g * V(a, b);\n        I(y__w[0], a) <+ 0.5 * V(y__w[0], \
                 a);\n        I(y__w[1], a) <+ 0.25 * V(y__w[1], a);\n        I(a, b) <+ 2.0 * V(v[0], b);\n        I(a, b) <+ 3.0 * \
                 V(v[1], b);\n        I(v[0], b) <+ 7.0 * V(v[0], b);\n        I(v[1], b) <+ 9.0 * V(v[1], b);\n    end"
            ),
            vec![
                ("a", "a", 7.5),
                ("a", "v[0]", 2.0),
                ("a", "v[1]", 3.0),
                ("a", "y__w[0]", -1.0),
                ("a", "y__w[1]", -0.5),
                ("v[0]", "v[0]", 7.0),
                ("v[1]", "v[1]", 9.0),
            ],
        ),
    ];
    let mut rows = BusRows::default();
    for (name, modules, top, twin, entries) in &forms {
        rows.push(Case::new(name, modules.clone(), top, twin, None), entries);
    }
    let mut found = Found::default();
    rows.check(group, &mut found)?;

    // The same array with the port of the module at other nets: refused where the instances
    // are flattened, without a place, with the message of a select of that port, once
    let name = "array_named_as_module_other_nets";
    let refusal = "refused: bus port 'd' of instance 'y' (module 'mid') is connected to nets that are not the bits of one bus in \
                   their order, here or further up, and 'd[i]' selects a bit of it with an index that is not an integer literal: \
                   connect the port to a bus or to a net";
    let src = format!(
        "`include \"disciplines.vams\"\n{}{}",
        at_w("mid[0:1]", genvar),
        module("top", "a, b", &at_nets)
    );
    for (mode, (way, ..)) in MODES.iter().enumerate() {
        found.checks += 1;
        let said = compiled(&format!("{group}_{name}"), &src, mode)?.err();
        if said.as_deref() != Some(refusal) {
            found.wrong.push(format!("{name}{way}: {said:?}, expected {refusal}"));
        }
    }
    found.conclude()
}
