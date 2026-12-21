//! Integer literals with a base: `'h 837FF`, `4'b1001`, `4 'shf`.
//!
//! "The second form specifies a based constant, which shall be composed of up to three
//! tokens—an optional size constant, an apostrophe character (', ASCII 0x27) followed by a
//! base format character, and the digits representing the value of the number. It shall be
//! legal to macro substitute these three tokens." (Verilog-AMS 2023, 2.6.1). The value is an
//! integer of the analog language, 32 bits in two's complement: with a size the digits are
//! cut from the left or padded with zeros to that many bits, and with `s` in front of the
//! base these bits are a number in two's complement ("The s designator does not affect the
//! bit pattern specified, only its interpretation."). Without a size the number has 32 bits.
//!
//! Before (compiler `942d75de`) the apostrophe was an unknown token.
//!
//! In the text of a test a literal stands as `#[literal|decimal]#`. The file is compiled
//! with the literal and, as its twin, with the decimal number that is worked out by hand,
//! without `-s`, with it and with `-O 0`. The two are compiled one after the other from a
//! file of one name, because a library has the name of its file: the library of the file is
//! the library of its twin, byte for byte. Its modules have the conductance that is worked
//! out by hand. What is refused, with its message and its place, is in the UI tests
//! `based_number_*.va`.

use std::panic::{catch_unwind, AssertUnwindSafe};

use camino::Utf8PathBuf;
use mini_harness::Result;
use openvaf::{CompilationTermination, LLVMCodeGenOptLevel};

use crate::compile_opts;
use crate::load::{load_osdi_lib, osdi_str, EvalFlags, OsdiDescriptor};

/// Without `-s`, with it, and with `-O 0`: what it is called, `compact`, and whether the
/// code is not optimized
const MODES: [(&str, bool, bool); 3] =
    [("", true, false), (" (-s)", false, false), (" (-O 0)", true, true)];

/// `text`, in which a literal stands as `#[literal|decimal]#`, with the literals, and its
/// twin with the decimal numbers
fn texts(text: &str) -> (String, String) {
    let (mut with, mut twin) = (String::new(), String::new());
    let mut rest = text;
    while let Some((before, behind)) = rest.split_once("#[") {
        let (marked, behind) = behind.split_once("]#").expect("a marked text ends with ]#");
        let (literal, decimal) = marked.rsplit_once('|').expect("a marked text has a |");
        with += before;
        with += literal;
        twin += before;
        twin += decimal;
        rest = behind;
    }
    (with + rest, twin + rest)
}

/// `literal` beside the decimal number `hand`, as [`texts`] reads it. A negative number is
/// the unary minus of a decimal number, and the least one a difference: the language has
/// no literal for either.
fn lit(literal: &str, hand: i64) -> String {
    match hand {
        -2147483648 => format!("#[{literal}|(-2147483647 - 1)]#"),
        hand if hand < 0 => format!("#[{literal}|({hand})]#"),
        hand => format!("#[{literal}|{hand}]#"),
    }
}

/// The library of `text`, compiled in the mode `mode` of [`MODES`] from the file of the
/// case `case`, and where it is: an `Err` says why there is none
fn library(
    case: &str,
    text: &str,
    mode: usize,
) -> Result<std::result::Result<(Vec<u8>, Utf8PathBuf), String>> {
    let (_, compact, unoptimized) = MODES[mode];
    let file = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_based_numbers_{case}_{mode}.va"));
    std::fs::write(&file, format!("`include \"disciplines.vams\"\n{text}"))?;
    let mut opts = compile_opts(&file, compact);
    if unoptimized {
        opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
    }
    Ok(match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
        Ok(Ok(CompilationTermination::Compiled { lib_file })) => {
            Ok((std::fs::read(&lib_file)?, lib_file))
        }
        Ok(Ok(CompilationTermination::FatalDiagnostic)) => Err("is refused".to_owned()),
        Ok(Err(err)) => Err(format!("is refused: {err:#}")),
        Err(_) => Err("ends the compiler with a panic".to_owned()),
    })
}

/// The current into the first node of an instance of `desc` with 1 V there and 0 V at
/// every other node: the conductance from that node to the others
fn conductance(desc: &'static OsdiDescriptor) -> Result<f64> {
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    let nodes: Vec<&'static str> =
        sim.nodes.iter().copied().filter(|node| *node != "gnd").collect();
    for (k, node) in nodes.iter().enumerate() {
        sim.set_voltage(node, f64::from(u8::from(k == 0)));
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC | EvalFlags::INITIAL_STEP);
    instance.load_dae(&model, &mut sim);
    Ok(sim.read_residual(nodes[0]).0)
}

fn close(found: f64, hand: f64) -> bool {
    (found - hand).abs() <= 1e-12 * hand.abs()
}

/// The file `text` of the case `case` against its twin, in the three modes: both compile,
/// to the same bytes, and each module of `rows` has the conductance in siemens that is
/// worked out by hand. What is not as expected goes to `wrong`. Returns the number of
/// checks.
fn check(case: &str, text: &str, rows: &[(&str, f64)], wrong: &mut Vec<String>) -> Result<usize> {
    let (text, twin) = texts(text);
    let mut count = 0;
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        count += 1;
        // the twin first: the library that stays in the file is that of the text
        let twin = library(case, &twin, mode)?;
        let lib_file = match (library(case, &text, mode)?, twin) {
            (Ok((bytes, lib_file)), Ok((twin, _))) if bytes == twin => lib_file,
            (Ok((bytes, _)), Ok((twin, _))) => {
                wrong.push(format!(
                    "{case}{flag}: a library of {} bytes, which is not that of its twin of {} \
                     bytes",
                    bytes.len(),
                    twin.len()
                ));
                continue;
            }
            (Err(why), Ok(_)) => {
                wrong.push(format!("{case}{flag}: the file {why}; its twin compiles"));
                continue;
            }
            (Ok(_), Err(why)) => {
                wrong.push(format!("{case}{flag}: the file compiles; its twin {why}"));
                continue;
            }
            (Err(why), Err(twin)) => {
                wrong.push(format!("{case}{flag}: the file {why}; its twin {twin}"));
                continue;
            }
        };
        let libs = unsafe { load_osdi_lib(&lib_file)? };
        for &(module, hand) in rows {
            count += 1;
            let Some(desc) = libs.iter().find(|desc| unsafe { osdi_str(desc.name) } == module)
            else {
                wrong.push(format!("{case}{flag}: no module {module}"));
                continue;
            };
            match conductance(desc) {
                Ok(found) if close(found, hand) => (),
                Ok(found) => wrong
                    .push(format!("{case}{flag}: {module} has {found:e} S, by hand {hand:e} S")),
                Err(err) => wrong.push(format!("{case}{flag}: {module}: {err:?}")),
            }
        }
    }
    Ok(count)
}

fn report(wrong: &[String], count: usize) {
    assert!(
        wrong.is_empty(),
        "{} of {count} checks are not as expected:\n{}",
        wrong.len(),
        wrong.iter().take(80).cloned().collect::<Vec<_>>().join("\n")
    );
}

const HEAD: &str = "    inout p, n;\n    electrical p, n;\n";

/// The module `name` with the ports `p` and `n` and the items `items`
fn module(name: &str, items: &str) -> String {
    format!("module {name}(p, n);\n{HEAD}{items}endmodule\n")
}

/// The module `name` of [`module`] with the conductance `value` between its ports
fn valued(name: &str, value: &str) -> String {
    module(name, &format!("    analog I(p, n) <+ ({value}) * V(p, n);\n"))
}

/// The literals of [`values`]: the name of the module, the literal, and its value by hand
const LITERALS: &[(&str, &str, i64)] = &[
    // the examples of 2.6.1 without x, z and ?
    ("ex1_decimal", "659", 659),
    ("ex1_hex", "'h 837FF", 538623),
    ("ex1_octal", "'o7460", 3888),
    ("ex2_binary", "4'b1001", 9),
    ("ex2_decimal", "5 'D 3", 3),
    ("ex3_minus", "-8 'd 6", -6),
    ("ex3_signed", "4 'shf", -1),
    ("ex3_minus_signed", "-4 'sd15", 1),
    ("ex5_plain", "27_195_000", 27195000),
    ("ex5_binary", "16'b0011_0101_0001_1111", 13599),
    ("ex5_hex", "32 'h 12ab_f001", 313257985),
    // one bit
    ("one_bit_1", "1'b1", 1),
    ("one_bit_0", "1'b0", 0),
    ("one_bit_signed", "1'sb1", -1),
    ("one_bit_cut", "1'd3", 1),
    ("one_bit_cut_even", "1'd2", 0),
    // 31 bits
    ("bits31_max", "31'h7fffffff", 2147483647),
    ("bits31_signed", "31'sh7fffffff", -1),
    ("bits31_signed_positive", "31'sh3fffffff", 1073741823),
    ("bits31_cut", "31'hffffffff", 2147483647),
    // 32 bits
    ("bits32_max", "32'h7fffffff", 2147483647),
    ("bits32_decimal_max", "32'd2147483647", 2147483647),
    ("bits32_zero", "32'h0", 0),
    ("bits32_signed_max", "32'sh7fffffff", 2147483647),
    ("bits32_signed_minus_one", "32'shffffffff", -1),
    ("bits32_signed_least", "32'sh80000000", -2147483648),
    ("bits32_signed_decimal", "32'sd4294967295", -1),
    ("bits32_signed_cut", "32'sh1_0000_0001", 1),
    // without a size: 32 bits
    ("unsized_max", "'h7fffffff", 2147483647),
    ("unsized_decimal_max", "'d2147483647", 2147483647),
    ("unsized_binary_max", "'b01111111111111111111111111111111", 2147483647),
    ("unsized_zero", "'b0", 0),
    ("unsized_octal", "'o17", 15),
    ("unsized_signed_small", "'sd7", 7),
    ("unsized_signed_minus_one", "'shffffffff", -1),
    ("unsized_signed_least", "'sh80000000", -2147483648),
    ("unsized_signed_decimal", "'sd4294967295", -1),
    ("unsized_signed_decimal_least", "'sd2147483648", -2147483648),
    ("unsized_signed_octal", "'so37777777777", -1),
    ("unsized_signed_binary", "'sb11111111111111111111111111111111", -1),
    ("unsized_zeros_in_front", "'h000000000ff", 255),
    ("unsized_many_zeros_in_front", "'h00000000000000000000ff", 255),
    ("unsized_decimal_zeros_in_front", "'d00000000000000000000000012", 12),
    // cut from the left
    ("cut_hex", "4'hff", 15),
    ("cut_hex_9_bits", "8'h1ff", 255),
    ("cut_octal", "3'o17", 7),
    ("cut_decimal", "4'd17", 1),
    ("cut_signed", "4'shff", -1),
    ("cut_signed_to_the_sign", "4'sh18", -8),
    ("cut_signed_decimal", "8'sd255", -1),
    ("cut_signed_decimal_128", "8'sd128", -128),
    ("cut_more_than_64_bits", "8'hfffffffffffffffffffff00", 0),
    ("cut_more_than_64_bits_signed", "8'sh1_0000_0000_0000_0000_7f", 127),
    ("cut_more_than_64_bits_decimal", "4'd18446744073709551617", 1),
    // padded with zeros
    ("pad_small", "8'h5", 5),
    ("pad_signed", "8'sh7f", 127),
    ("pad_signed_one", "16'sb1", 1),
    ("pad_signed_f", "8'shf", 15),
    ("signed_byte_least", "8'sh80", -128),
    ("signed_decimal", "8'sd3", 3),
    ("signed_decimal_127", "8'sd127", 127),
    // the base and the digits in either case
    ("upper_hex", "'HABCDEF", 11259375),
    ("lower_hex", "'habcdef", 11259375),
    ("mixed_hex", "'hAbCdEf", 11259375),
    ("upper_signed", "8'SH7F", 127),
    ("upper_s", "8'Sd3", 3),
    ("upper_base_lower_s", "4'sHf", -1),
    ("upper_binary", "4'B1010", 10),
    ("upper_octal", "6'O77", 63),
    ("upper_decimal", "'D99", 99),
    // underscores
    ("underscore_inside", "'hf_f", 255),
    ("underscore_last", "'hff_", 255),
    ("underscore_many", "8'b1_1_1_1__0000", 240),
    ("underscore_size", "1_6'hff_ff", 65535),
    ("underscore_decimal", "'d1_000_000", 1000000),
    // white space between the size and the apostrophe, and between the base and the digits
    ("blank_none", "8'sh80", -128),
    ("blank_both", "8  'sh  80", -128),
    ("blank_tabs", "4\t'b\t1001", 9),
    ("blank_many", "'h    ff", 255),
    ("blank_line_break", "4\n        'b1001", 9),
    ("blank_comment", "4 /* bits */ 'b1001", 9),
    ("blank_line_comment", "4 // bits\n        'b 1001", 9),
    // the size with zeros in front
    ("size_zero_in_front", "08'hff", 255),
    ("size_32_zero_in_front", "032'h1", 1),
    // a minus in front is the unary minus
    ("minus_sized", "-8'd6", -6),
    ("minus_signed", "-4'shf", 1),
    ("minus_unsized", "- 'sd1", -1),
];

/// Every form of the literal and its value: the examples of the standard, one bit, 31 and
/// 32 bits, the largest and the least integer, digits that are cut from the left and padded
/// with zeros, the signed patterns, both cases, underscores and white space; and literals in
/// expressions of integers and of reals from 1e-30 to 1e30
pub fn values() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut rows: Vec<(&str, f64)> = Vec::new();
    for &(name, literal, hand) in LITERALS {
        text += &valued(name, &lit(literal, hand));
        rows.push((name, hand as f64));
    }
    let mut m = |name: &'static str, value: &str, hand: f64| {
        text += &valued(name, value);
        rows.push((name, hand));
    };
    m("sum", "#[4'd9|9]# + #['h10|16]# - #[2'sb11|(-1)]#", 26.0);
    m("shift", "#[8'h01|1]# << #[4'd4|4]#", 16.0);
    m("bit_and", "#[8'hf0|240]# & #[8'h3c|60]#", 48.0);
    m("modulo", "#[8'd200|200]# % #[8'sh7|7]#", 4.0);
    m("power", "pow(#[2'd2|2]#, #[4'd10|10]#)", 1024.0);
    m("signed_is_negative", "(#[4'shf|(-1)]# < 0) ? #[4'd2|2]# : #[4'd3|3]#", 2.0);
    m("unsigned_is_positive", "(#[4'hf|15]# < 0) ? #[4'd2|2]# : #[4'd3|3]#", 3.0);
    m("real_product", "#[4'd2|2]# * 1.5", 3.0);
    m("real_tiny", "#[4'd2|2]# * 1e-30", 2e-30);
    m("real_one", "#[4'd2|2]# * 1.0", 2.0);
    m("real_huge", "#[4'd2|2]# * 1e30", 2e30);
    m("real_quotient", "1.0 / #[4'sh8|(-8)]#", -0.125);
    drop(m);
    text += &module(
        "real_variable",
        "    real x = #[8'hff|255]#;\n    analog I(p, n) <+ x * V(p, n);\n",
    );
    rows.push(("real_variable", 255.0));

    let mut wrong = Vec::new();
    let count = check("values", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// Every place of an integer number: the value and the range of a parameter, a
/// `localparam`, the first value of a variable, a `case` item, the range and an index of a
/// bus and of an array, the head of a loop on a genvar and of a `repeat`, the arguments of
/// functions, the value of an attribute, and the text of a macro
pub fn places() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut rows: Vec<(&str, f64)> = Vec::new();
    let mut m = |name: &'static str, items: &str, hand: f64| {
        text += &module(name, items);
        rows.push((name, hand));
    };
    let flow = "    analog I(p, n) <+ q * V(p, n);\n";
    m("param_value", &format!("    parameter integer q = #[8'h10|16]#;\n{flow}"), 16.0);
    m("param_real_value", &format!("    parameter real q = #[8 'sh f0|(-16)]#;\n{flow}"), -16.0);
    m(
        "param_range",
        &format!("    parameter integer q = 2 from [#[4'h1|1]# : #[8'hff|255]#];\n{flow}"),
        2.0,
    );
    m(
        "param_exclude",
        &format!(
            "    parameter integer q = 2 from [0 : #['o 11|9]#] exclude #['d5|5]# exclude \
             [#[3'b110|6]# : #[3'b111|7]#];\n{flow}"
        ),
        2.0,
    );
    m("local_param", &format!("    localparam integer q = #['o17|15]#;\n{flow}"), 15.0);
    m("first_value", &format!("    integer q = #[4'd9|9]#;\n{flow}"), 9.0);
    m(
        "case_item",
        "    parameter integer i = 6;\n    real x;\n    analog begin\n        case (i)\n            \
         #[4'b0101|5]#: x = 1.0;\n            #[4'b0110|6]#, #['h7|7]#: x = 2.0;\n            \
         default: x = 0.0;\n        endcase\n        I(p, n) <+ x * V(p, n);\n    end\n",
        2.0,
    );
    m(
        "bus_range",
        "    electrical [#[2'd3|3]#:#[1'b0|0]#] w;\n    analog begin\n        I(p, w[3]) <+ 2 * \
         V(p, w[3]);\n        I(w[3], w[0]) <+ V(w[3], w[0]);\n        I(w[0], n) <+ V(w[0], \
         n);\n    end\n",
        2.0,
    );
    m(
        "bus_index",
        "    electrical [3:0] w;\n    analog begin\n        I(p, w[#[2'd3|3]#]) <+ 2 * V(p, \
         w[#['h3|3]#]);\n        I(w[#[4 'b 11|3]#], w[#[1'b0|0]#]) <+ V(w[3], w[#['o0|0]#]);\n        \
         I(w[0], n) <+ V(w[0], n);\n    end\n",
        2.0,
    );
    m(
        "array_range",
        "    real x[#[2'b11|3]#:#['d0|0]#];\n    analog begin\n        x[0] = 1.0;\n        x[1] = \
         1.0;\n        x[2] = 1.0;\n        x[3] = 5.0;\n        I(p, n) <+ x[3] * V(p, n);\n    \
         end\n",
        5.0,
    );
    m(
        "array_index",
        "    real x[3:0];\n    analog begin\n        x[0] = 1.0;\n        x[1] = 1.0;\n        x[2] \
         = 1.0;\n        x[#[2'd3|3]#] = 5.0;\n        I(p, n) <+ x[#['h 3|3]#] * V(p, n);\n    \
         end\n",
        5.0,
    );
    m(
        "array_pattern",
        "    parameter real x[0:1] = '{#[4'd2|2]#, #[4'shf|(-1)]#};\n    analog I(p, n) <+ (x[0] \
         - x[#[1'b1|1]#]) * V(p, n);\n",
        3.0,
    );
    m(
        "genvar_loop",
        "    genvar k;\n    analog begin\n        for (k = #['d0|0]#; k < #[2'd2|2]#; k = k + \
         #[1'b1|1]#)\n            I(p, n) <+ 3 * V(p, n);\n    end\n",
        6.0,
    );
    m(
        "repeat_count",
        "    real x;\n    analog begin\n        x = 0.0;\n        repeat (#[4'd3|3]#)\n            x \
         = x + #[8'h02|2]#;\n        I(p, n) <+ x * V(p, n);\n    end\n",
        6.0,
    );
    m(
        "function_argument",
        "    analog function real add;\n        input u, v;\n        real u, v;\n        add = u + \
         v + #[2'b10|2]#;\n    endfunction\n    analog I(p, n) <+ add(#[4'd2|2]#, max(#[2'd3|3]#, \
         #['sh1|1]#)) * V(p, n);\n",
        7.0,
    );
    m(
        "attribute_value",
        "    (* k = #[8'hff|255]#, m = #['sh 1|1]# *) real x;\n    analog begin\n        x = \
         1.0;\n        I(p, n) <+ x * V(p, n);\n    end\n",
        1.0,
    );
    m(
        "strobe_argument",
        "    analog begin\n        $strobe(\"%d\", #[8'hff|255]#);\n        I(p, n) <+ 4 * V(p, \
         n);\n    end\n",
        4.0,
    );
    drop(m);
    // "It shall be legal to macro substitute these three tokens.": the whole literal and
    // its size from a macro, a literal as the argument of a macro and in the text of a
    // macro with an argument
    text += "`define WHOLE #[8'h1f|31]#\n`define SIGNED #[4 'shf|(-1)]#\n`define SIZE \
             8\n`define TWICE(x) ((x) + (x))\n`define PLUS(x) ((x) + #[4'b0011|3]#)\n";
    let mut m = |name: &'static str, value: &str, hand: f64| {
        text += &valued(name, value);
        rows.push((name, hand));
    };
    m("macro_whole", "`WHOLE", 31.0);
    m("macro_whole_signed", "`SIGNED", -1.0);
    m("macro_size", "#[`SIZE'h1f|31]#", 31.0);
    m("macro_size_blanks", "#[`SIZE 'h 1f|31]#", 31.0);
    m("macro_size_signed", "#[`SIZE 'shf0|(-16)]#", -16.0);
    m("macro_argument", "`TWICE(#[4'b1001|9]#)", 18.0);
    m("macro_text", "`PLUS(#['o10|8]#)", 11.0);
    drop(m);

    let mut wrong = Vec::new();
    let count = check("places", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The forms of [`many`], by turns, and the value of each
const FORMS: [(&str, i64); 8] = [
    ("4'b1001", 9),
    ("'h ff", 255),
    ("8 'sh ff", -1),
    ("'o17", 15),
    ("5 'D 3", 3),
    ("16'b0011_0101_0001_1111", 13599),
    ("4 'shf", -1),
    ("32 'h 0000_f001", 61441),
];

/// One, 8 and 64 literals in one expression and in the statements of a module
pub fn many() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut rows: Vec<(String, f64)> = Vec::new();
    for n in [1usize, 8, 64] {
        let forms = || FORMS.iter().cycle().take(n);
        let hand: i64 = forms().map(|(_, hand)| hand).sum();
        let sum: Vec<String> = forms().map(|&(literal, hand)| lit(literal, hand)).collect();
        text += &valued(&format!("sum{n}"), &sum.join(" + "));
        rows.push((format!("sum{n}"), hand as f64));
        let stmts: String = forms()
            .map(|&(literal, hand)| format!("        x = x + {};\n", lit(literal, hand)))
            .collect();
        text += &module(
            &format!("stmts{n}"),
            &format!(
                "    integer x;\n    analog begin\n        x = 0;\n{stmts}        I(p, n) <+ x * \
                 V(p, n);\n    end\n"
            ),
        );
        rows.push((format!("stmts{n}"), hand as f64));
    }
    let rows: Vec<(&str, f64)> = rows.iter().map(|(name, hand)| (name.as_str(), *hand)).collect();

    let mut wrong = Vec::new();
    let count = check("many", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// A module with literals in the value of its parameter and in its analog block, with
/// white space between their tokens: the conductance 3 `g` between its ports, 6 S
const LEAF: &str = "module leaf(p, n);\n    inout p, n;\n    electrical p, n;\n    parameter \
                    integer g = #[4 'd 2|2]#;\n    analog I(p, n) <+ g * #[2 'b 11|3]# * V(p, \
                    n);\nendmodule\n";

/// Literals in a module that is instantiated and in the values that an instantiation gives,
/// one, two and three levels down, with 8 and 64 instances, in the range of an array of
/// instances and in the index of a bit of a bus port: the instance is what it is with the
/// decimal numbers
pub fn instances() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = LEAF.to_owned();
    // one level: a value by name, by order, and none
    text += &module(
        "one",
        "    leaf #(.g(#[4 'shf|(-1)]#)) x1(p, n);\n    leaf #(#[8 'h 10|16]#) x2(p, n);\n    leaf \
         x3(p, n);\n",
    );
    // two and three levels
    text += &module(
        "mid",
        "    parameter integer h = #['o 7|7]#;\n    leaf #(.g(h + #[1'b1|1]#)) x1(p, n);\n",
    );
    text += &module("two", "    mid #(.h(#[3'd5|5]#)) y1(p, n);\n    mid y2(p, n);\n");
    text += &module(
        "three",
        "    two z1(p, n);\n    one z2(p, n);\n    mid #(.h(#[32 'sh ffff_fffe|(-2)]#)) z3(p, \
         n);\n",
    );
    // 8 and 64 instances, each with another form of the literal
    let mut rows: Vec<(String, f64)> = Vec::new();
    for n in [8usize, 64] {
        let forms = || FORMS.iter().take(7).cycle().take(n);
        let units: String = forms()
            .enumerate()
            .map(|(k, &(literal, hand))| {
                format!("    leaf #(.g({})) x{k}(p, n);\n", lit(literal, hand))
            })
            .collect();
        text += &module(&format!("many{n}"), &units);
        let hand: i64 = forms().map(|(_, hand)| hand).sum();
        rows.push((format!("many{n}"), 3.0 * hand as f64));
    }
    // the range of an array of instances
    text += &module("array", "    leaf #(.g(#['h4|4]#)) xa [#[2'd1|1]#:#[1'b0|0]#] (p, n);\n");
    // A bit of a bus port of a module that is instantiated, and the flow into it. The index
    // of the flow is read as a constant expression that is no decimal number is: its twin
    // is `(1)`, with which the library keeps the flow into every bit of the port.
    text += "module bits(a, n);\n    inout [1:0] a;\n    inout n;\n    electrical [1:0] a;\n    \
             electrical n;\n    real ia;\n    analog begin\n        I(a[#[1'b1|1]#], n) <+ 2 * \
             V(a[#['h1|1]#], n);\n        I(a[#[1'b0|0]#], n) <+ 5 * V(a[#['d0|0]#], n);\n        \
             ia = I(<a[#[2 'sb 01|(1)]#]>);\n    end\nendmodule\n";
    text += &module(
        "bus",
        "    electrical [1:0] w;\n    bits b1(w, n);\n    analog begin\n        I(p, \
         w[#[1'b1|1]#]) <+ 4 * V(p, w[#['b1|1]#]);\n        I(p, w[#['o0|0]#]) <+ 7 * V(p, \
         w[#[4'h0|0]#]);\n    end\n",
    );
    rows.extend([
        ("leaf".to_owned(), 6.0),
        ("one".to_owned(), 51.0),
        ("mid".to_owned(), 24.0),
        ("two".to_owned(), 42.0),
        ("three".to_owned(), 90.0),
        ("array".to_owned(), 24.0),
        ("bus".to_owned(), 11.0),
    ]);
    let rows: Vec<(&str, f64)> = rows.iter().map(|(name, hand)| (name.as_str(), *hand)).collect();

    let mut wrong = Vec::new();
    let count = check("instances", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The examples of the standard, as it prints them (2.6.1, Examples 1, 2, 3 and 5, without
/// the numbers with x, z and ? and without the two that it gives as illegal), each in a
/// module of the test: the conductance is the sum of the numbers of the example
pub fn standard() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut rows: Vec<(&str, f64)> = Vec::new();
    let mut m = |name: &'static str, stmts: &str, hand: f64| {
        text += &module(
            name,
            &format!(
                "    integer a, b, c;\n    analog begin\n        a = 0;\n        b = 0;\n        c \
                 = 0;\n{stmts}        I(p, n) <+ (a + b + c) * V(p, n);\n    end\n"
            ),
        );
        rows.push((name, hand));
    };
    m(
        "example1",
        "        a = 659;      // is a decimal number\n        b = #['h 837FF|538623]#; // is a \
         hexadecimal number\n        c = #['o7460|3888]#;  // is an octal number\n",
        543170.0,
    );
    m(
        "example2",
        "        a = #[4'b1001|9]#;  // is a 4-bit binary number\n        b = #[5 'D 3|3]#;  // is \
         a 5-bit decimal number\n",
        12.0,
    );
    m(
        "example3",
        "        a = #[-8 'd 6|(-6)]#;  // this defines the two's complement of 6,\n                 \
         // held in 8 bits—equivalent to -(8'd 6)\n        b = #[4 'shf|(-1)]#;  // this denotes \
         the 4-bit number '1111', to\n                 // be interpreted as a 2's complement \
         number,\n                 // or '-1'. This is equivalent to -4'h 1\n        c = #[-4 \
         'sd15|(-(-1))]#; // this is equivalent to -(-4'd 1), or '0001'\n",
        -6.0,
    );
    m(
        "example5",
        "        a = 27_195_000;\n        b = #[16'b0011_0101_0001_1111|13599]#;\n        c = #[32 \
         'h 12ab_f001|313257985]#;\n",
        340466584.0,
    );
    drop(m);

    let mut wrong = Vec::new();
    let count = check("standard", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// Controls, which hold with the compiler before as well: a text without a literal with a
/// base is compiled twice to the same bytes; an apostrophe and a base in a string, in a
/// comment, in a text that `` `ifdef `` skips and in the line of a `` `pragma ``; the `'{`
/// of an assignment pattern; a macro with arguments
pub fn controls() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let plain = valued("plain", "659 + 27_195_000");
    let mut count = check("controls_twice", &plain, &[("plain", 27195659.0)], &mut wrong)?;
    let text = "`define ADD(x, y) ((x) + (y))\n`pragma it's 4'b1001 and 'h\n`ifdef NO_SUCH_MACRO\n \
                it's 'b\n 'h 4'\n`endif\n"
        .to_owned()
        + &module(
            "pattern",
            "    parameter real q[0:1] = '{1, 2};\n    analog I(p, n) <+ q[1] * V(p, n);\n",
        )
        + &module(
            "string_text",
            "    parameter string s = \"it's 'h ff\";\n    analog begin\n        $strobe(\"%s \
             4'b1001\", s);\n        I(p, n) <+ 3 * V(p, n);\n    end\n",
        )
        + &module(
            "comment",
            "    // 4'b1001 'h ff 'hzz\n    /* 8'shff\n       0'd1 */\n    analog I(p, n) <+ 4 * \
             V(p, n);\n",
        ) + &valued("macro_arguments", "`ADD(4, 5)");
    let rows = [("pattern", 2.0), ("string_text", 3.0), ("comment", 4.0), ("macro_arguments", 9.0)];
    count += check("controls_apostrophes", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// What has no value as an integer of the analog language, each in a file of its own: the
/// name of the file and the statement
const REFUSED: &[(&str, &str)] = &[
    ("digit_x", "r = 3'b01x;"),
    ("digit_upper_x", "r = 12'hX;"),
    ("digit_z", "r = 16'hz;"),
    ("digit_question_mark", "r = 16'sd?;"),
    ("digit_of_no_base_b", "r = 'b102;"),
    ("digit_of_no_base_o", "r = 'o8;"),
    ("digit_of_no_base_d", "r = 'd1a;"),
    ("digit_of_no_base_h", "r = 'hfg;"),
    ("underscore_first", "r = 'h_ff;"),
    ("no_digits", "r = 4'b;"),
    ("no_digits_unsized", "r = 'h;"),
    ("minus_behind_the_base", "r = 8 'd -6;"),
    ("line_break_behind_the_base", "r = 8 'h\n        ff;"),
    ("blank_behind_the_apostrophe", "r = ' h ff;"),
    ("apostrophe_alone", "r = 4';"),
    ("size_0", "r = 0'h1;"),
    ("size_33", "r = 33'h1;"),
    ("size_huge", "r = 99999999999'd1;"),
    ("too_large_unsized", "r = 'hffffffff;"),
    ("too_large_first", "r = 'd2147483648;"),
    ("too_large_32_bits", "r = 32'hffffffff;"),
    ("too_large_decimal", "r = 'd4294967295;"),
    ("too_large_33_bits", "r = 'h1ffffffff;"),
    ("too_large_65_bits", "r = 'h1ffffffffffffffff;"),
    ("signed_33_bits", "r = 'sh1ffffffff;"),
    ("signed_decimal_33_bits", "r = 'sd4294967296;"),
    ("real_in_front", "r = 1.5'hff;"),
    ("two_literals", "r = 4'h3 'h5;"),
    ("two_bases", "r = 'h1 'h2;"),
    ("illegal_4af", "r = 4af;"),
    ("two_numbers", "r = 1 2;"),
    ("base_and_digits_of_two_macros", "r = 8 `BASE `DIGITS;"),
    ("digits_of_a_macro_argument", "r = `HEX(1f);"),
];

/// What is an error is refused in the three modes, and does not end the compiler
pub fn refused() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut wrong = Vec::new();
    for (mode, (flag, compact, unoptimized)) in MODES.into_iter().enumerate() {
        for &(name, stmt) in REFUSED {
            let file = dir.join(format!("openvaf_based_numbers_refused_{name}_{mode}.va"));
            let text = format!(
                "`include \"disciplines.vams\"\n`define BASE 'h\n`define DIGITS 1f\n`define \
                 HEX(x) 'h x\n{}",
                module(
                    "m",
                    &format!(
                        "    integer r;\n    analog begin\n        {stmt}\n        I(p, n) <+ r * \
                         V(p, n);\n    end\n"
                    )
                )
            );
            std::fs::write(&file, text)?;
            let mut opts = compile_opts(&file, compact);
            if unoptimized {
                opts.opt_lvl = LLVMCodeGenOptLevel::LLVMCodeGenLevelNone;
            }
            let what = match catch_unwind(AssertUnwindSafe(|| openvaf::compile(&opts))) {
                Ok(Ok(CompilationTermination::FatalDiagnostic)) => continue,
                Ok(Ok(CompilationTermination::Compiled { .. })) => "compiles".to_owned(),
                Ok(Err(err)) => format!("is refused another way: {err:#}"),
                Err(_) => "ends the compiler with a panic".to_owned(),
            };
            wrong.push(format!("{name}{flag} {what}"));
        }
    }
    report(&wrong, 3 * REFUSED.len());
    Ok(())
}

/// A module with the bus port `d` of the range `range` and the port `q`: 2 S from the bit
/// that the index `low` selects to `q`, and 3 S from the bit that `high` selects. The
/// indices stand as [`texts`] reads them.
fn bus_leaf(name: &str, range: &str, low: &str, high: &str) -> String {
    format!(
        "module {name}(d, q);\n    inout [{range}] d;\n    inout q;\n    electrical [{range}] \
         d;\n    electrical q;\n    analog begin\n        I(d[{low}], q) <+ 2 * V(d[{low}], \
         q);\n        I(d[{high}], q) <+ 3 * V(d[{high}], q);\n    end\nendmodule\n"
    )
}

/// The module `name` with the bus port `c` of the range `range`, the port `n` and the
/// items `items`: its first node is `c[0]`
fn bus_top(name: &str, range: &str, items: &str) -> String {
    format!(
        "module {name}(c, n);\n    inout [{range}] c;\n    inout n;\n    electrical [{range}] \
         c;\n    electrical n;\n{items}endmodule\n"
    )
}

/// The rows of [`check`] for modules whose names are made
fn hand(rows: &[(String, f64)]) -> Vec<(&str, f64)> {
    rows.iter().map(|(name, hand)| (name.as_str(), *hand)).collect()
}

/// The forms of a literal as the index of a bit of a bus: the name of the case, the literal
/// for 0 and the literal for 1
const INDEX_FORMS: &[(&str, &str, &str)] = &[
    ("unsized", "'h0", "'h1"),
    ("sized", "1'b0", "1'b1"),
    ("sized_decimal", "2'd0", "2'd1"),
    ("signed", "'sh0", "'sh1"),
    ("signed_sized", "2'sb00", "2'sb01"),
    ("upper", "'H0", "1'B1"),
    ("upper_signed", "'SD0", "2'SH1"),
    ("blanks", "'h 0", "1 'b 1"),
    ("blanks_around", " 4 'sd 0 ", "  2 'h 1  "),
    ("tabs", "'h\t0", "1\t'b\t1"),
    ("underscores", "'b0_0", "8'h0_1"),
    ("octal", "'o0", "3'o1"),
    ("cut", "1'b10", "1'h3"),
    ("comment", "1 /* c */ 'b0", "1 /* c */ 'b1"),
    ("wide", "32'h0000_0000", "32'sh0000_0001"),
    ("beside_a_decimal", "0", "'h1"),
    ("decimal_beside", "'d0", "1"),
];

/// The forms with a minus in front, and of a signed number that is negative: the name of
/// the case, the literal for 0 and the literal for -1
const NEGATIVE_FORMS: &[(&str, &str, &str)] = &[
    ("minus_unsized", "'h0", "-'h1"),
    ("minus_sized", "1'b0", "-1'b1"),
    ("minus_blanks", " 'd 0 ", " - 2 'sd 1 "),
    ("signed_bit", "1'sb0", "1'sb1"),
    ("signed_hex", "4'sh0", "4'shf"),
    ("signed_32_bits", "'sh0", "'shffff_ffff"),
    ("minus_zero", "-'h0", "-'sh1"),
];

/// A literal with a base as the index of a bit of a bus port, in a module that is
/// instantiated with the port at nets that are not the bits of one bus in their order (a
/// concatenation, scalar nets, a port that is left open), one, two and three levels down
/// and in 8 and 64 instances. There the flattening reads the index from the text of the
/// module, and the bit that an integer literal selects is the net at its place: the
/// instance is what it is with the decimal number. Before, the literal was no integer
/// literal there, and the file was refused without a place (`... selects a bit of it with
/// an index that is not an integer literal`).
pub fn bus_bits() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    let concatenation = |name: &str, leaf: &str| {
        module(name, &format!("    electrical [1:0] w;\n    {leaf} x1({{p, w[1]}}, n);\n"))
    };

    // The forms of the literal, the port at `{p, w[1]}`: bit 1 is `p`, 3 S
    let mut text = String::new();
    let mut rows: Vec<(String, f64)> = Vec::new();
    for &(name, zero, one) in INDEX_FORMS {
        let leaf = format!("leaf_{name}");
        text += &bus_leaf(&leaf, "1:0", &lit(zero, 0), &lit(one, 1));
        text += &concatenation(&format!("top_{name}"), &leaf);
        rows.push((format!("top_{name}"), 3.0));
    }
    let mut count = check("bus_bits_forms", &text, &hand(&rows), &mut wrong)?;

    // A minus in front and a signed number that is negative, the bus `[0:-1]`: bit 0 is
    // `p`, 2 S. The minus of a negative number, the bus `[1:0]`: bit 1 is `p`, 3 S.
    let mut text = String::new();
    let mut rows: Vec<(String, f64)> = Vec::new();
    for &(name, zero, minus_one) in NEGATIVE_FORMS {
        let leaf = format!("leaf_{name}");
        text += &bus_leaf(&leaf, "0:-1", &lit(zero, 0), &format!("#[{minus_one}|-1]#"));
        text += &concatenation(&format!("top_{name}"), &leaf);
        rows.push((format!("top_{name}"), 2.0));
    }
    for (name, one) in [("minus_of_minus_one", "-1'sb1"), ("minus_of_32_bits", "- 'shffff_ffff")] {
        let leaf = format!("leaf_{name}");
        text += &bus_leaf(&leaf, "1:0", &lit("'o0", 0), &lit(one, 1));
        text += &concatenation(&format!("top_{name}"), &leaf);
        rows.push((format!("top_{name}"), 3.0));
    }
    count += check("bus_bits_minus", &text, &hand(&rows), &mut wrong)?;

    // What the port is connected to: a bus in its order, the bits of one bus in the other
    // order, a part of a bus, scalar nets, one net twice, nothing, and by name
    let leaf = bus_leaf("leaf", "1:0", &lit("'h0", 0), &lit("1'b1", 1));
    let text = leaf.clone()
        + &bus_top("at_a_bus", "1:0", "    leaf x1(c, n);\n")
        + &bus_top("other_order", "1:0", "    leaf x1({c[0], c[1]}, n);\n")
        + &bus_top("at_a_part", "3:0", "    leaf x1(c[1:0], n);\n")
        + &module("scalars", "    electrical e;\n    leaf x1({p, e}, n);\n")
        + &module("scalars_other_order", "    electrical e;\n    leaf x1({e, p}, n);\n")
        + &module("one_net_twice", "    leaf x1({p, p}, n);\n")
        + &module("open", "    leaf x1(, n);\n    analog I(p, n) <+ 7 * V(p, n);\n")
        + &module("by_name", "    electrical [1:0] w;\n    leaf x1(.q(n), .d({p, w[1]}));\n");
    let rows = [
        ("at_a_bus", 2.0),
        ("other_order", 3.0),
        ("at_a_part", 2.0),
        ("scalars", 3.0),
        ("scalars_other_order", 2.0),
        ("one_net_twice", 5.0),
        ("open", 7.0),
        ("by_name", 3.0),
    ];
    count += check("bus_bits_connections", &text, &rows, &mut wrong)?;

    // Two and three levels: the concatenation at the top, with an index of its own in the
    // module between (5 S more at bit 1), and at the lowest instantiation
    let mid = |name: &str, items: &str| {
        format!(
            "module {name}(d, q);\n    inout [1:0] d;\n    inout q;\n    electrical [1:0] d;\n    \
             electrical q;\n{items}endmodule\n"
        )
    };
    let own = format!(
        "    leaf x1(d, q);\n    analog I(d[{}], q) <+ 5 * V(d[{}], q);\n",
        lit("'h1", 1),
        lit("1'b1", 1)
    );
    let mut text = leaf
        + &mid("mid", "    leaf x1(d, q);\n")
        + &mid("mid_own", &own)
        + &mid("mid2", "    mid y1(d, q);\n")
        + &mid("mid_other_order", "    leaf x1({d[0], d[1]}, q);\n")
        + &mid("mid2_other_order", "    mid_other_order y1(d, q);\n")
        + &concatenation("two", "mid")
        + &concatenation("two_own", "mid_own")
        + &concatenation("three", "mid2")
        + &bus_top("three_inner", "1:0", "    mid2_other_order z1(c, n);\n");
    // 8 and 64 instances, of four modules with another form of the literal each
    let forms = [("'h0", "'h1"), ("1'b0", "1'b1"), ("2 'sd 0", "2 'sb 01"), ("'O0", "8'H0_1")];
    for (k, (zero, one)) in forms.into_iter().enumerate() {
        text += &bus_leaf(&format!("leaf{k}"), "1:0", &lit(zero, 0), &lit(one, 1));
    }
    for n in [8usize, 64] {
        let units: String =
            (0..n).map(|k| format!("    leaf{} x{k}({{p, w[1]}}, n);\n", k % 4)).collect();
        text += &module(&format!("many{n}"), &format!("    electrical [1:0] w;\n{units}"));
    }
    let rows = [
        ("two", 3.0),
        ("two_own", 8.0),
        ("three", 3.0),
        ("three_inner", 3.0),
        ("many8", 24.0),
        ("many64", 192.0),
    ];
    count += check("bus_bits_levels", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// A literal with a base as the index of a bit of a bus port of an instance in a path
/// (`x1.d['h1]`), of an element of the branch of a bus port in a path (`x1.pd['h1]`) and in
/// the module of the instance (`I(pd['h0])`): the module is what it is with the decimal
/// number. Before, the path was refused without a place where the port is at a
/// concatenation (`... a path leads to one bit of it that an integer selects`), the path to
/// an element everywhere, and the element in the module of the instance was read as an
/// index that is no integer literal is, with every bit of the port behind a branch.
///
/// The modules that read the flow of an element have no conductance by hand here: it
/// needs the unknown of that flow. They have the bytes of their twins.
pub fn bus_paths() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut wrong = Vec::new();
    // `x1.d[1]` is `p` at `{p, w[1]}`: 3 S of the instance and 4 S for each path
    let path = |name: &str, indices: &[&str]| {
        let reads: Vec<String> =
            indices.iter().map(|index| format!("V(x1.d[{}], n)", lit(index, 1))).collect();
        module(
            name,
            &format!(
                "    electrical [1:0] w;\n    leaf x1({{p, w[1]}}, n);\n    analog I(p, n) <+ 4 * \
                 ({});\n",
                reads.join(" + ")
            ),
        )
    };
    // `x1.d[-1]` is `p` at `{w[1], p}` with the bus `[0:-1]`: 3 S and 4 S
    let minus = |name: &str, index: &str| {
        module(
            name,
            &format!(
                "    electrical [1:0] w;\n    leaf_minus x1({{w[1], p}}, n);\n    analog I(p, n) \
                 <+ 4 * V(x1.d[#[{index}|-1]#], n);\n"
            ),
        )
    };
    let text = bus_leaf("leaf", "1:0", "0", "1")
        + &bus_leaf("leaf_minus", "0:-1", "0", "-1")
        + &path("bit", &["'h1"])
        + &path("bit_forms", &["'h1", " 1 'b 1 ", "2'sb01", "'H1"])
        + &minus("bit_minus", "-1'b1")
        + &minus("bit_signed", "1'sb1")
        + &bus_top(
            "bit_at_a_bus",
            "1:0",
            &format!(
                "    leaf x1(c, n);\n    analog I(c[0], n) <+ 4 * V(x1.d[{}], n);\n",
                lit("1'b0", 0)
            ),
        );
    let rows = [
        ("bit", 7.0),
        ("bit_forms", 19.0),
        ("bit_minus", 7.0),
        ("bit_signed", 7.0),
        ("bit_at_a_bus", 6.0),
    ];
    let mut count = check("bus_paths_bits", &text, &rows, &mut wrong)?;

    // the branch of the bus port: `pd[0]` is the leftmost bit, `d[1]`
    let branch = |name: &str, read: &str| {
        format!(
            "module {name}(d, q);\n    inout [1:0] d;\n    inout q;\n    electrical [1:0] d;\n    \
             electrical q;\n    branch (<d>) pd;\n    analog begin\n        I(d[0], q) <+ 2 * \
             V(d[0], q){read};\n        I(d[1], q) <+ 3 * V(d[1], q);\n    end\nendmodule\n"
        )
    };
    let text = branch("leaf", "")
        + &module(
            "element_by_a_path",
            &format!(
                "    electrical [1:0] w;\n    leaf x1({{p, w[1]}}, n);\n    analog I(p, n) <+ 0.5 \
                 * I(x1.pd[{}]);\n",
                lit("'h1", 1)
            ),
        );
    count += check("bus_paths_element", &text, &[], &mut wrong)?;

    let text = branch("leaf", &format!(" + 0.5 * I(pd[{}])", lit("'h0", 0)))
        + &bus_top("element_at_a_bus", "1:0", "    leaf x1(c, n);\n")
        + &module(
            "element_at_a_concatenation",
            "    electrical [1:0] w;\n    leaf x1({p, w[1]}, n);\n",
        );
    count += check("bus_paths_in_the_module", &text, &[], &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The forms of [`conditional`] that stand 1, 8 and 64 times, by turns: the text without a
/// blank, its twin, and the value with `en` at 1
const CONDITIONALS: [(&str, &str, i64); 4] = [
    ("'d1?2:3", "'d1 ? 2 : 3", 2),
    ("4'd0?2:3", "4'd0 ? 2 : 3", 3),
    ("'D7?en:5", "'D7 ? en : 5", 1),
    ("'sd0?en:5", "'sd0 ? en : 5", 5),
];

/// A decimal number with a base in front of the conditional operator, without a blank
/// between them (`'d1?2.0:1.0`). "decimal_number ::= unsigned_number | [ size ]
/// decimal_base unsigned_number | [ size ] decimal_base x_digit { _ } | [ size ]
/// decimal_base z_digit { _ }" (Verilog-AMS 2023, Syntax 2-2): the digits of such a number have
/// no `?`, so the `?` behind them is the operator. Each text stands beside its twin with
/// blanks around the operators: the same bytes, and the value that is worked out by hand,
/// with reals from 1e-30 to 1e30, integers and strings, 1, 8 and 64 times, in the value of
/// a parameter and in a module that is instantiated one, two and three levels down.
/// Before, the `?` and the letters and digits behind it were taken into the number, and
/// the text was refused.
pub fn conditional() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut text = String::new();
    let mut rows: Vec<(String, f64)> = Vec::new();
    let mut m = |name: &str, value: &str, hand: f64| {
        text += &module(
            name,
            &format!("    parameter integer en = 1;\n    analog I(p, n) <+ ({value}) * V(p, n);\n"),
        );
        rows.push((name.to_owned(), hand));
    };
    m("plain", "#['d1?2.0:1.0|'d1 ? 2.0 : 1.0]#", 2.0);
    m("zero", "#['d0?2.0:3.0|'d0 ? 2.0 : 3.0]#", 3.0);
    m("upper", "#['D1?2.0:1.0|'D1 ? 2.0 : 1.0]#", 2.0);
    m("sized", "#[4'd9?en:3|4'd9 ? en : 3]#", 1.0);
    m("sized_cut", "#[1'd2?en:3|1'd2 ? en : 3]#", 3.0);
    m("blanks", "#[4 'd 9?en + 4:3|4 'd 9 ? en + 4 : 3]#", 5.0);
    m("with_sign", "#[4'sd15?5.0:7.0|4'sd15 ? 5.0 : 7.0]#", 5.0);
    m("with_sign_upper", "#['SD0?5.0:7.0|'SD0 ? 5.0 : 7.0]#", 7.0);
    m("underscore", "#['d1_0?2:3|'d1_0 ? 2 : 3]#", 2.0);
    m("underscore_last", "#['d0_?2:3|'d0_ ? 2 : 3]#", 3.0);
    m("compared", "#[en == 'd1?2:3|en == 'd1 ? 2 : 3]#", 2.0);
    m("compared_not", "#[en == 'd2?2:3|en == 'd2 ? 2 : 3]#", 3.0);
    m("nested", "#['d1?'d0?5.0:6.0:7.0|'d1 ? 'd0 ? 5.0 : 6.0 : 7.0]#", 6.0);
    m("tiny", "#['d1?1e-30:1.0|'d1 ? 1e-30 : 1.0]#", 1e-30);
    m("huge", "#['d1?1e30:1.0|'d1 ? 1e30 : 1.0]#", 1e30);
    m("strings", "(#['d1?\"on\":\"off\"|'d1 ? \"on\" : \"off\"]#) == \"on\" ? 4.0 : 9.0", 4.0);
    for count in [1usize, 8, 64] {
        let forms = || CONDITIONALS.iter().cycle().take(count);
        let sum: Vec<String> =
            forms().map(|(short, twin, _)| format!("(#[{short}|{twin}]#)")).collect();
        let hand: i64 = forms().map(|(.., hand)| hand).sum();
        m(&format!("sum{count}"), &sum.join(" + "), hand as f64);
    }
    drop(m);
    // in the value of a parameter and in a module that is instantiated: 2 * 3 S
    text += &module(
        "leaf",
        "    parameter integer g = #['d1?2:3|'d1 ? 2 : 3]#;\n    analog I(p, n) <+ g * \
         (#[2'd3?3.0:4.0|2'd3 ? 3.0 : 4.0]#) * V(p, n);\n",
    );
    text +=
        &module("one", "    leaf #(.g(#['d0?7:8|'d0 ? 7 : 8]#)) x1(p, n);\n    leaf x2(p, n);\n");
    text += &module("two", "    one y1(p, n);\n    leaf y2(p, n);\n");
    text += &module("three", "    two z1(p, n);\n    two z2(p, n);\n");
    rows.extend([
        ("leaf".to_owned(), 6.0),
        ("one".to_owned(), 30.0),
        ("two".to_owned(), 36.0),
        ("three".to_owned(), 72.0),
    ]);
    let rows: Vec<(&str, f64)> = rows.iter().map(|(name, hand)| (name.as_str(), *hand)).collect();

    let mut wrong = Vec::new();
    let count = check("conditional", &text, &rows, &mut wrong)?;
    report(&wrong, count);
    Ok(())
}

/// The minus of the smallest integer of [`minus_of_the_least`], written with a base, and
/// its twin
const LEAST_FORMS: [(&str, &str); 3] = [
    ("-'sh80000000", "-(-2147483647 - 1)"),
    ("-32'sh8000_0000", "-(-2147483647 - 1)"),
    ("- 'sh80000000", "- (-2147483647 - 1)"),
];

/// The minus of the smallest integer, written with a base (`-'sh80000000`), as the value of
/// an attribute of a nature or of a discipline. It has no value in 32 bits, so it is no
/// number with a sign that is read there, as `-(-2147483647 - 1)` is none: the same bytes
/// as that twin, and the conductance of the module, whose nets have the discipline.
/// Before, the literal was negated where the value is read, which ended the compiler. What
/// is refused (the index of an instance in a path, the range of an array of instances, the
/// `abstol` of a nature without a parent) is in the UI tests `based_number_min_*.va`.
pub fn minus_of_the_least() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // an attribute of a nature, the `abstol` of a nature with a parent, an override of the
    // potential and of the flow, an attribute of a discipline
    let file = |nature: &str, child: &str, potential: &str, flow: &str, discipline: &str| {
        format!(
            "nature Least_v;\n    units = \"V\";\n    access = LV;\n    abstol = 1e-6;\n    \
             least = {nature};\nendnature\nnature Least_i;\n    units = \"A\";\n    access = \
             LI;\n    abstol = 1e-12;\nendnature\nnature Least_child : Least_v;\n    abstol = \
             {child};\nendnature\ndiscipline least_d;\n    potential Least_v;\n    flow \
             Least_i;\n    potential.abstol = {potential};\n    flow.least = {flow};\n    least \
             = {discipline};\nenddiscipline\nmodule least(p, n);\n    inout p, n;\n    least_d \
             p, n;\n    analog LI(p, n) <+ LV(p, n) * 2.0;\nendmodule\n"
        )
    };
    let mut wrong = Vec::new();
    let mut count = 0;
    for (k, (literal, twin)) in LEAST_FORMS.into_iter().enumerate() {
        let least = format!("#[{literal}|{twin}]#");
        let (least, plain) = (least.as_str(), "1e-3");
        let texts = [
            ("nature", file(least, plain, plain, plain, plain)),
            ("child", file(plain, least, plain, plain, plain)),
            ("potential", file(plain, plain, least, plain, plain)),
            ("flow", file(plain, plain, plain, least, plain)),
            ("discipline", file(plain, plain, plain, plain, least)),
            ("all", file(least, least, least, least, least)),
        ];
        for (place, text) in texts {
            count += check(&format!("least_{place}_{k}"), &text, &[("least", 2.0)], &mut wrong)?;
        }
    }
    report(&wrong, count);
    Ok(())
}
