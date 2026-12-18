use hir::diagnostics::sink::Buffer;
use hir::diagnostics::ConsoleSink;
use hir::CompilationDB;
use indoc::indoc;

#[test]
fn invalid_attr() {
    let src = indoc! {r#"
        module test;
            (* units=1, desc=xx, group=foo*bar, type=2  *) parameter real foo=2.0, bar=3.0;
            (* type="foo"  *) parameter real test=1.0;
            (* units=1, desc=xx *) real init;
            aliasparam alias=foo;
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let mut buf = Buffer::no_color();
    {
        let mut sink = ConsoleSink::buffer(&db, &mut buf);
        sink.annonymize_paths();
        super::collect_modules(&db, false, &mut sink);
    }
    expect_test::expect![[r#"
        error: illegal expression supplied to 'units' attribute; expected a string literal
          --> /root.va:2:8
          |
        2 |     (* units=1, desc=xx, group=foo*bar, type=2  *) parameter real foo=2.0, bar=3.0;
          |        ^^^^^^^ expected a string literal

        error: illegal expression supplied to 'desc' attribute; expected a string literal
          --> /root.va:2:17
          |
        2 |     (* units=1, desc=xx, group=foo*bar, type=2  *) parameter real foo=2.0, bar=3.0;
          |                 ^^^^^^^ expected a string literal

        error: illegal expression supplied to 'group' attribute; expected a string literal
          --> /root.va:2:26
          |
        2 |     (* units=1, desc=xx, group=foo*bar, type=2  *) parameter real foo=2.0, bar=3.0;
          |                          ^^^^^^^^^^^^^ expected a string literal

        error: illegal expression supplied to 'type' attribute; expected a string literal
          --> /root.va:2:41
          |
        2 |     (* units=1, desc=xx, group=foo*bar, type=2  *) parameter real foo=2.0, bar=3.0;
          |                                         ^^^^^^ expected a string literal

        warning: unknown type "foo" expected "model" or "instance"
          --> /root.va:3:8
          |
        3 |     (* type="foo"  *) parameter real test=1.0;
          |        ^^^^^^^^^^ unknown type

        error: illegal expression supplied to 'units' attribute; expected a string literal
          --> /root.va:4:8
          |
        4 |     (* units=1, desc=xx *) real init;
          |        ^^^^^^^ expected a string literal

        error: illegal expression supplied to 'desc' attribute; expected a string literal
          --> /root.va:4:17
          |
        4 |     (* units=1, desc=xx *) real init;
          |                 ^^^^^^^ expected a string literal

        error: could not compile `root.va` due to 6 previous errors; 1 warning emitted

    "#]]
    .assert_eq(&String::from_utf8(buf.into_inner()).unwrap());
}

#[test]
fn parameters() {
    let src = indoc! {r#"
        module test;
            (* units="m", desc="hmm", group="foo", type="instance" *) parameter real foo=2.0, bar=3.0;
            aliasparam alias=foo;
            (* type="model" *) parameter real module_param=3.0;
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let modules = super::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    assert_eq!(modules.len(), 1);
    let params: Vec<_> = modules[0].params.iter().map(|(k, v)| (k.name(&db), v)).collect();
    expect_test::expect![[r#"
        [
            (
                "foo",
                ParamInfo {
                    name: "foo",
                    alias: [
                        "alias",
                    ],
                    unit: "m",
                    description: "hmm",
                    group: "foo",
                    is_instance: true,
                    is_local: false,
                    follows_instance: false,
                    of_model_only: false,
                },
            ),
            (
                "bar",
                ParamInfo {
                    name: "bar",
                    alias: [],
                    unit: "m",
                    description: "hmm",
                    group: "foo",
                    is_instance: true,
                    is_local: false,
                    follows_instance: false,
                    of_model_only: false,
                },
            ),
            (
                "module_param",
                ParamInfo {
                    name: "module_param",
                    alias: [],
                    unit: "",
                    description: "",
                    group: "",
                    is_instance: false,
                    is_local: false,
                    follows_instance: false,
                    of_model_only: false,
                },
            ),
        ]
    "#]]
    .assert_debug_eq(&params);
}

// "Since gate_cap depends on the value of gate_width and gate_length, a modification of
// gate_width or gate_length changes the value of gate_cap." (6.3.4): a parameter of the
// model that reads one of the instance follows the instance.
#[test]
fn params_follow_the_instance() {
    let src = indoc! {r#"
        module test;
            (* type="instance" *) parameter real w=1.0;
            parameter real g=1m;
            parameter real area=2*w;
            parameter real cap=3*area;
            parameter real kept=5*g;
            localparam real half=w/2;
            parameter real quarter=half/2;
            localparam real twice=2*g;
            parameter real last=10*twice;
            parameter real mult=2*$mfactor;
            parameter real seen=$param_given(w) ? 1.0 : 2.0;
            parameter real lim=0.5 from [0:w);
            parameter real excl=0.5 exclude w;
            parameter real c[0:1]='{7.0, w};
            parameter real d[0:1]='{7.0, g};
            parameter real pick=c[0];
            parameter real same=d[1];
            (* type="model" *) parameter real forced=2*w, plain=2*g;
            parameter real next=3*forced;
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let mut buf = Buffer::no_color();
    let modules = {
        let mut sink = ConsoleSink::buffer(&db, &mut buf);
        sink.annonymize_paths();
        super::collect_modules(&db, false, &mut sink).unwrap()
    };
    assert_eq!(String::from_utf8(buf.into_inner()).unwrap(), "");
    assert_eq!(modules.len(), 1);
    let names = |select: &dyn Fn(&super::ParamInfo) -> bool| -> Vec<String> {
        let params = modules[0].params.iter().filter(|(_, info)| select(info));
        params.map(|(param, _)| param.name(&db).to_string()).collect()
    };
    // of the model for the simulator, with a value for each instance: in the order of
    // their declarations, an array with all of its elements
    let expected = [
        "area", "cap", "quarter", "mult", "seen", "lim", "excl", "c[0]", "c[1]", "pick", "forced",
        "next",
    ];
    assert_eq!(names(&|info| info.follows_instance), expected);
    // each of them is in the data of the instance, as the parameters of the instance and
    // the local ones are
    assert!(modules[0].params.values().all(|info| !info.follows_instance || info.is_instance));
    assert_eq!(names(&|info| info.is_instance && !info.follows_instance), ["w", "half", "twice"]);
    assert_eq!(names(&|info| info.is_local), ["half", "twice"]);
    // of the model, with one value: what reads the parameters of the model only
    let expected = ["g", "kept", "last", "d[0]", "d[1]", "same", "plain"];
    assert_eq!(names(&|info| !info.is_instance), expected);
    // and of the local ones the one that reads the model only
    assert_eq!(names(&|info| info.of_model_only), ["twice"]);
}

// A parameter of the model that calls an analog function follows the instance if the
// function reads, itself or through the functions it calls, what makes a parameter follow
// that reads it in its own value: a parameter of the instance (by its name, an element or
// the whole of an array, the argument of `$param_given`) or a parameter that follows. A
// function that reads parameters of the model only does not make it follow.
#[test]
fn params_follow_the_instance_through_functions() {
    let src = indoc! {r#"
        module test;
            analog function real fi;
                input x;
                real x;
                fi = x * w;
            endfunction
            analog function real fm;
                input x;
                real x;
                fm = x * g;
            endfunction
            analog function real fi2;
                input x;
                real x;
                fi2 = 1.0 + fi(x);
            endfunction
            analog function real fgiven;
                input x;
                real x;
                fgiven = $param_given(w) ? x : 2.0 * x;
            endfunction
            analog function real fsum;
                input v;
                real v[0:1];
                fsum = v[0] + v[1];
            endfunction
            analog function real felem;
                input x;
                real x;
                felem = x * ai[1];
            endfunction
            analog function real fwhole;
                input x;
                real x;
                fwhole = x * fsum(ai);
            endfunction
            analog function real farea;
                input x;
                real x;
                farea = x * area;
            endfunction
            analog function real fmixed;
                input x;
                real x;
                fmixed = fm(x) + fi(x);
            endfunction
            (* type="instance" *) parameter real w=1.0;
            (* type="instance" *) parameter real ai[0:1]='{1.0, 2.0};
            parameter real g=1m;
            parameter real area=fi(2.0);
            parameter real kept=fm(5.0);
            parameter real two=fi2(1.0);
            parameter real seen=fgiven(1.0);
            parameter real elem=felem(1.0);
            parameter real whole=fwhole(1.0);
            parameter real lim=0.5 from [0:fi(1.0));
            parameter real excl=0.5 exclude fi(1.0);
            parameter real bound=0.5 from [0:fm(1.0));
            localparam real half=fi(0.5);
            parameter real quarter=half/2;
            localparam real twice=fm(2.0);
            parameter real last=10*twice;
            parameter real c[0:1]='{7.0, fi(1.0)};
            parameter real d[0:1]='{7.0, fm(1.0)};
            parameter real through=farea(1.0);
            parameter real mixed=fmixed(1.0);
            parameter real direct=2*w;
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let mut buf = Buffer::no_color();
    let modules = {
        let mut sink = ConsoleSink::buffer(&db, &mut buf);
        sink.annonymize_paths();
        super::collect_modules(&db, false, &mut sink).unwrap()
    };
    assert_eq!(String::from_utf8(buf.into_inner()).unwrap(), "");
    assert_eq!(modules.len(), 1);
    let names = |select: &dyn Fn(&super::ParamInfo) -> bool| -> Vec<String> {
        let params = modules[0].params.iter().filter(|(_, info)| select(info));
        params.map(|(param, _)| param.name(&db).to_string()).collect()
    };
    let expected = [
        "area", "two", "seen", "elem", "whole", "lim", "excl", "quarter", "c[0]", "c[1]",
        "through", "mixed", "direct",
    ];
    assert_eq!(names(&|info| info.follows_instance), expected);
    let expected = ["w", "ai[0]", "ai[1]", "half", "twice"];
    assert_eq!(names(&|info| info.is_instance && !info.follows_instance), expected);
    assert_eq!(names(&|info| info.is_local), ["half", "twice"]);
    // of the model, with one value: what reads the parameters of the model only
    let expected = ["g", "kept", "bound", "last", "d[0]", "d[1]"];
    assert_eq!(names(&|info| !info.is_instance), expected);
    // and of the local ones the one whose function reads the model only
    assert_eq!(names(&|info| info.of_model_only), ["twice"]);
}

// Functions that call each other, which is an error of theirs that is reported before the
// parameters are looked at: the reads of each function are taken once, and the walk ends.
/// The initial value of a variable of an analog function is computed with the value of
/// the parameter that calls the function: what it reads, the parameter reads.
#[test]
fn params_follow_through_the_variables_of_functions() {
    let src = indoc! {r#"
        module test;
            analog function real fi;
                input x;
                real x;
                fi = x * w;
            endfunction
            analog function real fvar;
                input x;
                real x;
                real t = w;
                fvar = x * t;
            endfunction
            analog function real fvarm;
                input x;
                real x;
                real t = g;
                fvarm = x * t;
            endfunction
            analog function real fcalls;
                input x;
                real x;
                real t = fi(2.0);
                fcalls = x * t;
            endfunction
            analog function real fgiven;
                input x;
                real x;
                real t = $param_given(w) ? 1.0 : 2.0;
                fgiven = x * t;
            endfunction
            analog function real fblk;
                input x;
                real x;
                begin : blk
                    real t = w;
                    fblk = x * t;
                end
            endfunction
            analog function real funused;
                input x;
                real x;
                real t = w;
                funused = x;
            endfunction
            analog function real farr;
                input x;
                real x;
                real v[0:1] = '{1.0, w};
                farr = x * v[0];
            endfunction
            analog function real fthrough;
                input x;
                real x;
                fthrough = 2.0 * fvar(x);
            endfunction
            analog function real farea;
                input x;
                real x;
                real t = area;
                farea = x * t;
            endfunction
            (* type="instance" *) parameter real w=1.0;
            parameter real g=1m;
            parameter real area=fvar(2.0);
            parameter real kept=fvarm(5.0);
            parameter real calls=fcalls(1.0);
            parameter real seen=fgiven(1.0);
            parameter real blk=fblk(1.0);
            parameter real unused=funused(1.0);
            parameter real arr=farr(1.0);
            parameter real through=fthrough(1.0);
            parameter real lim=0.5 from [0:fvar(1.0));
            parameter real bound=0.5 from [0:fvarm(1.0));
            localparam real half=fvar(0.5);
            parameter real quarter=half/2;
            parameter real second=farea(1.0);
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let mut buf = Buffer::no_color();
    let modules = {
        let mut sink = ConsoleSink::buffer(&db, &mut buf);
        sink.annonymize_paths();
        super::collect_modules(&db, false, &mut sink).unwrap()
    };
    assert_eq!(String::from_utf8(buf.into_inner()).unwrap(), "");
    assert_eq!(modules.len(), 1);
    let names = |select: &dyn Fn(&super::ParamInfo) -> bool| -> Vec<String> {
        let params = modules[0].params.iter().filter(|(_, info)| select(info));
        params.map(|(param, _)| param.name(&db).to_string()).collect()
    };
    let expected =
        ["area", "calls", "seen", "blk", "unused", "arr", "through", "lim", "quarter", "second"];
    assert_eq!(names(&|info| info.follows_instance), expected);
    // of the model, with one value: what reads the parameters of the model only
    assert_eq!(names(&|info| !info.is_instance), ["g", "kept", "bound"]);
}

#[test]
fn params_follow_through_functions_in_a_ring() {
    let src = indoc! {r#"
        module test;
            analog function real ring;
                input x;
                real x;
                ring = gnir(x) + g;
            endfunction
            analog function real gnir;
                input x;
                real x;
                gnir = ring(x) * w;
            endfunction
            analog function real lone;
                input x;
                real x;
                lone = lone(x) + g;
            endfunction
            (* type="instance" *) parameter real w=1.0;
            parameter real g=1m;
            parameter real p=ring(1.0);
            parameter real q=gnir(1.0);
            parameter real r=lone(1.0);
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let cu = db.compilation_unit();
    let modules = cu.modules(&db);
    assert_eq!(modules.len(), 1);
    let mut buf = Buffer::no_color();
    let info = {
        let mut sink = ConsoleSink::buffer(&db, &mut buf);
        super::ModuleInfo::collect(&db, cu, modules[0], &mut sink, false)
    };
    let follows = info.params.iter().filter(|(_, info)| info.follows_instance);
    let follows: Vec<String> = follows.map(|(param, _)| param.name(&db).to_string()).collect();
    assert_eq!(follows, ["p", "q"]);
}

// "Units and descriptions specified for block-level variables shall be ignored by the
// simulator, but can be used for documentation purposes." (3.2.1)
#[test]
fn opvars_are_of_the_module() {
    let src = indoc! {r#"
        module test;
            (* desc="of the module" *) real top;
            analog begin : outer
                (* desc="of a block", units="V" *) real top, inner_only;
                begin : inner
                    (* units="A" *) real deep;
                    deep = 1.0;
                end
                top = 2.0;
                inner_only = 3.0;
            end
            (* units="s" *) integer last;
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let modules = super::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    assert_eq!(modules.len(), 1);
    let opvars: Vec<_> = modules[0].op_vars.iter().map(|(k, v)| (k.name(&db), v)).collect();
    expect_test::expect![[r#"
        [
            (
                "top",
                OpVar {
                    unit: "",
                    description: "of the module",
                },
            ),
            (
                "last",
                OpVar {
                    unit: "s",
                    description: "",
                },
            ),
        ]
    "#]]
    .assert_debug_eq(&opvars);
}

#[test]
fn opvars() {
    let src = indoc! {r#"
        module test;
            (* units="m", desc="hmm" *) real both1, both2=3.0;
            (* units="m" *) real units_;
            (* desc="hmm" *) real desc_;
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let modules = super::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    assert_eq!(modules.len(), 1);
    let params: Vec<_> = modules[0].op_vars.iter().map(|(k, v)| (k.name(&db), v)).collect();
    expect_test::expect![[r#"
        [
            (
                "both1",
                OpVar {
                    unit: "m",
                    description: "hmm",
                },
            ),
            (
                "both2",
                OpVar {
                    unit: "m",
                    description: "hmm",
                },
            ),
            (
                "units_",
                OpVar {
                    unit: "m",
                    description: "",
                },
            ),
            (
                "desc_",
                OpVar {
                    unit: "",
                    description: "hmm",
                },
            ),
        ]
    "#]]
    .assert_debug_eq(&params);
}

#[test]
fn bus_port_order() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module nonansi(d, out, e);
            input [0:3] d;
            output out;
            inout [2:1] e;
            electrical [0:3] d;
            electrical out;
            electrical [2:1] e;
            analog V(out) <+ V(d[0]) + V(d[3]) + V(e[1], e[2]);
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let modules = super::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
    let ports: Vec<_> =
        modules[0].module.ports(&db).into_iter().map(|port| port.name(&db).to_string()).collect();
    expect_test::expect![[r#"
        [
            "d[0]",
            "d[1]",
            "d[2]",
            "d[3]",
            "out",
            "e[1]",
            "e[2]",
        ]
    "#]]
    .assert_debug_eq(&ports);
}

#[test]
fn bus_port_classification() {
    // Every bit of a bus port must be a port and every bit of an internal bus an internal
    // node, independent of the order of the direction and discipline declarations.
    let cases = [
        "module m(d, out); electrical [0:3] d; electrical out; input [0:3] d; output out;
            electrical x; analog begin V(out) <+ V(d[3]); I(x) <+ V(x); end endmodule",
        "(*openvaf_allow=\"port_without_direction\"*) module m(d, out); electrical [0:3] d;
            electrical out; electrical x; analog begin V(out) <+ V(d[3]); I(x) <+ V(x); end endmodule",
        "module m(d, out); electrical [1:0] x; electrical [0:3] d; electrical out; input [0:3] d;
            output out; analog begin V(out) <+ V(d[3]); I(x[0]) <+ V(x[1]); end endmodule",
        "module m(a, out, b); electrical [0:1] a; electrical [0:2] b; electrical out;
            inout [0:2] b; output out; input [0:1] a; electrical y;
            analog begin V(out) <+ V(a[1]) + V(b[2]); I(y) <+ V(y); end endmodule",
    ];
    let mut res = String::new();
    for body in cases {
        let src = format!("`include \"disciplines.vams\"\n{body}\n");
        let db = CompilationDB::new_virtual(&src).unwrap();
        let modules = super::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
        let module = modules[0].module;
        let names = |nodes: Vec<hir::Node>| {
            nodes.into_iter().map(|node| node.name(&db).to_string()).collect::<Vec<_>>().join(" ")
        };
        res += &format!(
            "ports: {}; internal: {}\n",
            names(module.ports(&db)),
            names(module.internal_nodes(&db))
        );
    }
    expect_test::expect![[r#"
        ports: d[0] d[1] d[2] d[3] out; internal: x
        ports: d[0] d[1] d[2] d[3] out; internal: x
        ports: d[0] d[1] d[2] d[3] out; internal: x[0] x[1]
        ports: a[0] a[1] out b[0] b[1] b[2]; internal: y
    "#]]
    .assert_eq(&res);
}

#[test]
fn bus_port_forms() {
    // Terminal order and port/internal classification for the supported ANSI and
    // non-ANSI vector port forms. Bits are always listed from the lowest to the highest
    // index, contiguously at the position of the port in the module head.
    let analog = "analog V(out) <+ 0.0;";
    let cases = [
        // ANSI
        "module m(input electrical [0:3] d, output electrical out);",
        "module m(output electrical out, input electrical [0:3] d);",
        "module m(output electrical out, input electrical [0:1] d, inout electrical y);",
        "module m(input electrical [3:0] d, output electrical out);",
        "module m(input electrical [0:1] a, b, output electrical out);",
        "module m(input electrical [0:1] a, input electrical [2:0] b, output electrical out);",
        "module m(input electrical [0:0] d, output electrical out);",
        "module m(input electrical [-1:1] d, output electrical out);",
        "module m(input [0:3] d, output out); electrical [0:3] d; electrical out;",
        // non-ANSI
        "module m(d, out); input [0:3] d; output out; electrical [0:3] d; electrical out;",
        "module m(out, d); output out; input [0:3] d; electrical out; electrical [0:3] d;",
        "module m(a, out, b); input [0:1] a, b; output out; electrical [0:1] a, b; electrical out;",
        "module m(d, out); input electrical [0:3] d; output electrical out;",
        "module m(d, out); input [3:0] d; output out; electrical [3:0] d; electrical out;",
        "module m(d, out); input [0:0] d; output out; electrical [0:0] d; electrical out;",
        "module m(d, out); input [-1:1] d; output out; electrical [-1:1] d; electrical out;",
        "module m(d, out); input [0:1] d; output out; electrical [0:1] d, x; electrical out;",
        "module m(out, d); output out; inout [1:0] d; electrical out; electrical [1:0] d;",
    ];
    let mut res = String::new();
    for head in cases {
        let src = format!("`include \"disciplines.vams\"\n{head} {analog} endmodule\n");
        let db = CompilationDB::new_virtual(&src).unwrap();
        let modules = super::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap();
        let module = modules[0].module;
        let names = |nodes: Vec<hir::Node>| {
            nodes.into_iter().map(|node| node.name(&db).to_string()).collect::<Vec<_>>().join(" ")
        };
        res += &format!(
            "{head}\n    ports: {}; internal: {}\n",
            names(module.ports(&db)),
            names(module.internal_nodes(&db))
        );
    }
    expect_test::expect![[r#"
        module m(input electrical [0:3] d, output electrical out);
            ports: d[0] d[1] d[2] d[3] out; internal: 
        module m(output electrical out, input electrical [0:3] d);
            ports: out d[0] d[1] d[2] d[3]; internal: 
        module m(output electrical out, input electrical [0:1] d, inout electrical y);
            ports: out d[0] d[1] y; internal: 
        module m(input electrical [3:0] d, output electrical out);
            ports: d[0] d[1] d[2] d[3] out; internal: 
        module m(input electrical [0:1] a, b, output electrical out);
            ports: a[0] a[1] b[0] b[1] out; internal: 
        module m(input electrical [0:1] a, input electrical [2:0] b, output electrical out);
            ports: a[0] a[1] b[0] b[1] b[2] out; internal: 
        module m(input electrical [0:0] d, output electrical out);
            ports: d[0] out; internal: 
        module m(input electrical [-1:1] d, output electrical out);
            ports: d[-1] d[0] d[1] out; internal: 
        module m(input [0:3] d, output out); electrical [0:3] d; electrical out;
            ports: d[0] d[1] d[2] d[3] out; internal: 
        module m(d, out); input [0:3] d; output out; electrical [0:3] d; electrical out;
            ports: d[0] d[1] d[2] d[3] out; internal: 
        module m(out, d); output out; input [0:3] d; electrical out; electrical [0:3] d;
            ports: out d[0] d[1] d[2] d[3]; internal: 
        module m(a, out, b); input [0:1] a, b; output out; electrical [0:1] a, b; electrical out;
            ports: a[0] a[1] out b[0] b[1]; internal: 
        module m(d, out); input electrical [0:3] d; output electrical out;
            ports: d[0] d[1] d[2] d[3] out; internal: 
        module m(d, out); input [3:0] d; output out; electrical [3:0] d; electrical out;
            ports: d[0] d[1] d[2] d[3] out; internal: 
        module m(d, out); input [0:0] d; output out; electrical [0:0] d; electrical out;
            ports: d[0] out; internal: 
        module m(d, out); input [-1:1] d; output out; electrical [-1:1] d; electrical out;
            ports: d[-1] d[0] d[1] out; internal: 
        module m(d, out); input [0:1] d; output out; electrical [0:1] d, x; electrical out;
            ports: d[0] d[1] out; internal: x[0] x[1]
        module m(out, d); output out; inout [1:0] d; electrical out; electrical [1:0] d;
            ports: out d[0] d[1]; internal: 
    "#]]
    .assert_eq(&res);
}

/// Functions that pass the type check and that this back end has no equations for
/// are refused here: the lowering has no way to report them.
#[test]
fn functions_without_equations() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module test(a, b);
            inout a, b;
            electrical a, b;
            real x;
            analog function real stim;
                input u;
                real u;
                stim = u * ac_stim();
            endfunction
            analog begin
                x = stim(2.0);
                I(a, b) <+ ac_stim("ac", 2.0, 0.5);
                I(a, b) <+ noise_table({1, 2, 10, 3}, "n") + noise_table_log({1, 2, 10, 3});
                I(a, b) <+ white_noise(1e-20, "w") + flicker_noise(1e-20, 1.0, "f");
            end
        endmodule
    "#};
    let db = CompilationDB::new_virtual(src).unwrap();
    let mut buf = Buffer::no_color();
    let modules = {
        let mut sink = ConsoleSink::buffer(&db, &mut buf);
        sink.annonymize_paths();
        super::collect_modules(&db, false, &mut sink)
    };
    assert!(modules.is_none());
    expect_test::expect![[r#"
        error: function 'ac_stim' is currently not supported by OpenVAF
          --> /root.va:9:20
          |
        9 |         stim = u * ac_stim();
          |                    ^^^^^^^^^ unsupported function
          |
          = help: OSDI has no small-signal stimulus that a module could set

        error: function 'ac_stim' is currently not supported by OpenVAF
           --> /root.va:13:20
           |
        13 |         I(a, b) <+ ac_stim("ac", 2.0, 0.5);
           |                    ^^^^^^^^^^^^^^^^^^^^^^^ unsupported function
           |
           = help: OSDI has no small-signal stimulus that a module could set

        error: could not compile `root.va` due to 2 previous errors

    "#]]
    .assert_eq(&String::from_utf8(buf.into_inner()).unwrap());
}
