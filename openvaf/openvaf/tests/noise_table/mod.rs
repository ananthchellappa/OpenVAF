//! `noise_table()` and `noise_table_log()` (Verilog-AMS 2023, 4.6.4.3 and 4.6.4.4).
//!
//! "The noise_table() function interpolates a set of values to model a process where the
//! spectral density of the noise varies as a piecewise linear function of frequency."
//! "When the input is a vector it contains pairs of real numbers: the first number in each
//! pair is the frequency in Hertz and the second is the power." "For frequencies lower than
//! the lowest frequency in the value set, noise_table() returns the power specified for the
//! lowest frequency, and for frequencies higher than the highest frequency, noise_table()
//! returns the power specified for the highest frequency." `noise_table_log()` has, between
//! two pairs, "P = pow(10, log(p1) + (log(p2)-log(p1)) * (log(f)-log(f1)) / (log(f2)-log(f1)) )".
//!
//! A simulator asks a module for the densities of its noise sources at a frequency
//! (`load_noise`). What a module has there is compared, with `-s` and without, with the
//! power that is worked out here from the text of the standard, with values that are
//! worked out by hand, and with a twin of the module that has `white_noise()` with that
//! power.

use std::ffi::{CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::slice;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{
    osdi_str, record_log, take_log, EvalFlags, EvalRetFlags, OsdiDescriptor, OsdiModel,
    LOG_LVL_FATAL, NOISE_TYPE_FLICKER, NOISE_TYPE_TABLE, NOISE_TYPE_WHITE,
};

const T: f64 = 300.0;

/// The potentials of a, b and c
const AT: [f64; 3] = [0.5, 0.125, 1.0];

/// Frequencies below the pairs of the tests, on them, between them and above them
const FREQS: [f64; 18] = [
    0.0,
    1e-6,
    0.5,
    1.0,
    1.0000001,
    3.0,
    5.5,
    10.0,
    31.6,
    99.999,
    100.0,
    550.0,
    5e3,
    1e4,
    10001.0,
    1e9,
    1e30,
    f64::MAX,
];

/// The power at the frequency `f` of the pairs of a frequency and a power, from the text
/// of the standard. A power of zero has no logarithm: between such a pair and the next one
/// the power is zero, which is where the formula goes as that power goes to zero.
fn power(pairs: &[(f64, f64)], log: bool, f: f64) -> f64 {
    let mut pairs = pairs.to_vec();
    pairs.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
    let (first, last) = (pairs[0], pairs[pairs.len() - 1]);
    if f <= first.0 {
        return first.1;
    }
    if f >= last.0 {
        return last.1;
    }
    if let Some(pair) = pairs.iter().find(|pair| pair.0 == f) {
        return pair.1;
    }
    // "f1 is the largest frequency value in the input data less than f and f2 is the
    // smallest frequency larger than f (that is, f1 < f < f2)"
    let (f1, p1) = *pairs.iter().filter(|pair| pair.0 < f).last().unwrap();
    let (f2, p2) = *pairs.iter().find(|pair| pair.0 > f).unwrap();
    if !log {
        // the part of the way from f1 to f2
        let part = (f - f1) / (f2 - f1);
        return p1 + (p2 - p1) * part;
    }
    if p1 == 0.0 || p2 == 0.0 {
        return 0.0;
    }
    let exp = p1.log10()
        + (p2.log10() - p1.log10()) * (f.log10() - f1.log10()) / (f2.log10() - f1.log10());
    10f64.powf(exp)
}

/// `got` is `exp` within the relative tolerance `tol`; zero is zero
fn close(got: f64, exp: f64, tol: f64) -> bool {
    (got - exp).abs() <= tol * exp.abs()
}

fn src(decls: &str, stmts: &str) -> String {
    format!(
        "`include \"disciplines.vams\"\nmodule nt(a, b, c);\n    inout a, b, c;\n    electrical \
         a, b, c;\n    (* desc = \"y\" *) real y;\n    real x;\n{decls}\n    analog begin\n        \
         y = 0.0;\n        x = 0.0;\n{stmts}\n    end\nendmodule\n"
    )
}

fn real(v: f64) -> String {
    format!("({v:?})")
}

/// The pairs as an assignment pattern
fn vector(pairs: &[(f64, f64)]) -> String {
    let vals: Vec<String> =
        pairs.iter().map(|&(f, p)| format!("{}, {}", real(f), real(p))).collect();
    format!("'{{{}}}", vals.join(", "))
}

fn compile(test: &str, k: usize, compact: bool, src: &str) -> Option<&'static OsdiDescriptor> {
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())
        .unwrap()
        .join(format!("openvaf_noise_table_{test}_{compact}_{k}.va"));
    std::fs::write(&root_file, src).unwrap();
    let libs = catch_unwind(AssertUnwindSafe(|| compile_and_load_modules(&root_file, compact)));
    libs.ok()?.iter().find(|desc| unsafe { osdi_str(desc.name) } == "nt")
}

/// The name of the file `name` of the test `test`, among the temporary files
fn file_name(test: &str, name: &str) -> String {
    let dir = Utf8PathBuf::try_from(std::env::temp_dir()).unwrap();
    dir.join(format!("openvaf_noise_table_{test}_{name}.tbl")).as_str().replace('\\', "/")
}

/// Writes the file and returns its name
fn write_file(test: &str, name: &str, text: &str) -> String {
    let path = file_name(test, name);
    std::fs::write(&path, text).unwrap();
    path
}

/// A name for a string parameter
fn c_name(name: &str) -> &'static CStr {
    Box::leak(CString::new(name).unwrap().into_boxed_c_str())
}

/// The noise sources of the module: the name and the two nodes of each
fn sources(desc: &'static OsdiDescriptor) -> Vec<(String, String, String)> {
    let node = |n: u32| {
        if n == u32::MAX {
            "0".to_owned()
        } else {
            unsafe { osdi_str(desc.nodes()[n as usize].name) }.to_owned()
        }
    };
    desc.noise()
        .iter()
        .map(|source| {
            let name = unsafe { osdi_str(source.name) }.to_owned();
            (name, node(source.nodes.node_1), node(source.nodes.node_2))
        })
        .collect()
}

/// The types of the noise sources of the module
fn types(desc: &'static OsdiDescriptor) -> Vec<u32> {
    unsafe { slice::from_raw_parts(desc.noise_source_type, desc.num_noise_src as usize) }.to_vec()
}

/// What a module has for a simulator after the set-up of an instance and an evaluation
/// for a noise analysis
struct Seen {
    /// The densities of the sources at each frequency: none after a fatal error
    noise: Option<Vec<Vec<f64>>>,
    /// The fatal errors of the module
    said: Vec<String>,
}

fn look(
    desc: &'static OsdiDescriptor,
    set: &dyn Fn(&OsdiModel),
    v: [f64; 3],
    freqs: &[f64],
) -> Seen {
    let model = desc.new_model();
    set(&model);
    record_log();
    let noise = (|| -> Result<Option<Vec<Vec<f64>>>> {
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        for (node, v) in ["a", "b", "c"].into_iter().zip(v) {
            sim.set_voltage(node, v);
        }
        let flags = EvalFlags::ANALYSIS_NOISE | EvalFlags::CALC_NOISE;
        if instance.eval(&model, &mut sim, flags).contains(EvalRetFlags::EVAL_RET_FLAG_FATAL) {
            return Ok(None);
        }
        let noise = freqs
            .iter()
            .map(|&f| {
                instance.load_noise(&model, &mut sim, f);
                (0..desc.num_noise_src as usize).map(|i| sim.read_noise(i)).collect()
            })
            .collect();
        Ok(Some(noise))
    })();
    let said = take_log()
        .into_iter()
        .filter(|msg| msg.lvl & 7 == LOG_LVL_FATAL)
        .map(|msg| msg.msg)
        .collect();
    Seen { noise: noise.ok().flatten(), said }
}

/// One instance, evaluated at the potentials `vs` of a, b and c one after the other: for
/// each evaluation the densities at `freqs`, or what the module said in a fatal error
fn look_again(
    desc: &'static OsdiDescriptor,
    set: &dyn Fn(&OsdiModel),
    vs: &[[f64; 3]],
    freqs: &[f64],
) -> Vec<std::result::Result<Vec<Vec<f64>>, Vec<String>>> {
    let model = desc.new_model();
    set(&model);
    model.process_params().expect("the parameters are in their ranges");
    let mut instance = model.new_instance();
    let mut sim =
        instance.mock_simulation(&model, desc.num_terminals, T).expect("the instance is set up");
    let mut seen = Vec::new();
    for v in vs {
        for (node, &v) in ["a", "b", "c"].into_iter().zip(v) {
            sim.set_voltage(node, v);
        }
        record_log();
        let flags = EvalFlags::ANALYSIS_NOISE | EvalFlags::CALC_NOISE;
        let ret = instance.eval(&model, &mut sim, flags);
        let said: Vec<String> = take_log()
            .into_iter()
            .filter(|msg| msg.lvl & 7 == LOG_LVL_FATAL)
            .map(|msg| msg.msg)
            .collect();
        if ret.contains(EvalRetFlags::EVAL_RET_FLAG_FATAL) {
            seen.push(Err(said));
            continue;
        }
        assert!(said.is_empty(), "a fatal message without the flag: {said:?}");
        let noise = freqs
            .iter()
            .map(|&f| {
                instance.load_noise(&model, &mut sim, f);
                (0..desc.num_noise_src as usize).map(|i| sim.read_noise(i)).collect()
            })
            .collect();
        seen.push(Ok(noise));
    }
    seen
}

/// The densities of the only source of the module are the powers of the pairs at `freqs`
fn check_one(
    what: &str,
    desc: &'static OsdiDescriptor,
    set: &dyn Fn(&OsdiModel),
    pairs: &[(f64, f64)],
    log: bool,
    freqs: &[f64],
) {
    let seen = look(desc, set, AT, freqs);
    let noise = seen
        .noise
        .unwrap_or_else(|| panic!("{what}: a fatal error, the module says {:?}", seen.said));
    assert!(seen.said.is_empty(), "{what}: the module says {:?}", seen.said);
    for (&f, got) in freqs.iter().zip(&noise) {
        let exp = power(pairs, log, f);
        assert!(
            got.len() == 1 && close(got[0], exp, 1e-11),
            "{what}: at {f:e} Hz the densities are {got:?}, expected {exp:e}"
        );
    }
}

fn function(log: bool) -> &'static str {
    if log {
        "noise_table_log"
    } else {
        "noise_table"
    }
}

/// A vector of pairs in the call: in order and not, a single pair, integers, a
/// concatenation, a pair with no power; with a name and without one. The source is one
/// between the nets of the flow, of the type of a table.
pub fn values() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let sorted = [(1.0, 2e-18), (10.0, 4e-18), (100.0, 1e-18), (1e4, 3e-18)];
    let mixed = [(100.0, 1e-18), (1.0, 2e-18), (1e4, 3e-18), (10.0, 4e-18)];
    let one = [(50.0, 7e-20)];
    let none = [(1.0, 1e-18), (10.0, 0.0), (100.0, 4e-18)];
    // a pair in front of one with no power: it has its power at its own frequency
    let gap = [(1.0, 1e-18), (10.0, 2e-18), (100.0, 0.0), (1e4, 3e-18)];
    let wide = [(1e-12, 1e-300), (1e15, 1e300)];
    let ints = [(1.0, 2.0), (10.0, 4.0)];
    // (the vector, its pairs, the name of the source)
    let cases: Vec<(String, &[(f64, f64)], Option<&str>)> = vec![
        (vector(&sorted), &sorted, Some("tab")),
        (vector(&mixed), &sorted, None),
        (vector(&one), &one, Some("one")),
        (vector(&none), &none, Some("none")),
        (vector(&gap), &gap, Some("gap")),
        (vector(&wide), &wide, Some("wide")),
        ("'{1, 2, 10, 4}".to_owned(), &ints, Some("ints")),
        ("{1.0, 2.0, 10.0, 4.0}".to_owned(), &ints, Some("list")),
    ];
    for log in [false, true] {
        for compact in [true, false] {
            for (k, (vector, pairs, name)) in cases.iter().enumerate() {
                let call = match name {
                    Some(name) => format!("{}({vector}, \"{name}\")", function(log)),
                    None => format!("{}({vector})", function(log)),
                };
                let what = format!("compact={compact} {call}");
                let text = src("", &format!("        I(a, b) <+ 1e-3 * V(a, b) + {call};"));
                let k = 2 * k + log as usize;
                let desc = compile("values", k, compact, &text)
                    .unwrap_or_else(|| panic!("{what}: does not compile"));
                let name = name.unwrap_or("unnamed0").to_owned();
                assert_eq!(sources(desc), [(name, "a".to_owned(), "b".to_owned())], "{what}");
                assert_eq!(types(desc), [NOISE_TYPE_TABLE], "{what}");
                check_one(&what, desc, &|_| (), pairs, log, &FREQS);
            }
        }
    }
    Ok(())
}

/// The two calls of Figure 4-14, with values that are worked out by hand. "The
/// noise_table_log() function produces a straight line on a log-log plot from just two
/// points": the power is 1/f between 1 Hz and 1 MHz. "whereas the linear interpolation of
/// noise_table produces a series of curves between the interpolating points".
pub fn standard() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // (the statement, frequencies and the powers there)
    let cases: [(&str, &[(f64, f64)]); 2] = [
        (
            "V(a, b) <+ noise_table_log('{1,1, 1e6,1e-6});",
            &[
                (0.1, 1.0),
                (1.0, 1.0),
                (10.0, 0.1),
                (1e3, 1e-3),
                (3.7e3, 1.0 / 3.7e3),
                (1e6, 1e-6),
                (1e7, 1e-6),
            ],
        ),
        (
            "V(a, b) <+ noise_table('{1,1, 1e1,1e-1, 1e2,1e-2, 1e3,1e-3, 1e4,1e-4,\n            \
             1e5,1e-5, 1e6,1e-6});",
            &[
                (0.1, 1.0),
                (1.0, 1.0),
                (5.5, 0.55),
                (10.0, 0.1),
                (55.0, 0.055),
                (1e3, 1e-3),
                (5.5e5, 5.5e-6),
                (1e6, 1e-6),
                (1e7, 1e-6),
            ],
        ),
    ];
    for compact in [true, false] {
        for (k, (stmt, points)) in cases.iter().enumerate() {
            let what = format!("compact={compact} {stmt}");
            let desc = compile("standard", k, compact, &src("", &format!("        {stmt}")))
                .unwrap_or_else(|| panic!("{what}: does not compile"));
            let freqs: Vec<f64> = points.iter().map(|point| point.0).collect();
            let seen = look(desc, &|_| (), AT, &freqs);
            let noise = seen.noise.unwrap_or_else(|| panic!("{what}: fatal, {:?}", seen.said));
            for (&(f, exp), got) in points.iter().zip(&noise) {
                assert!(
                    got.len() == 1 && close(got[0], exp, 1e-12),
                    "{what}: at {f:e} Hz the densities are {got:?}, expected {exp:e}"
                );
            }
        }
    }
    Ok(())
}

/// The vector is an array parameter, or a pattern of parameters: the table is that of
/// the values that the parameters have at the set-up, also for an instance that is set up
/// again. A call under a condition, two calls, a call with a factor, a call in an analog
/// function, and a pattern with the temperature in it.
pub fn data_sources() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let first = [(1.0, 2e-18), (10.0, 4e-18), (100.0, 1e-18)];
    let second = [(2.0, 5e-18), (200.0, 3e-18), (20.0, 1e-18)];
    let flat =
        |pairs: &[(f64, f64)]| -> Vec<f64> { pairs.iter().flat_map(|&(f, p)| [f, p]).collect() };
    for log in [false, true] {
        let fun = function(log);
        for compact in [true, false] {
            let what = format!("compact={compact} {fun}");

            // an array parameter
            let decls = "    parameter real tab[0:5] = '{1.0, 2e-18, 10.0, 4e-18, 100.0, 1e-18};";
            let stmts = format!("        I(a, b) <+ 1e-3 * V(a, b) + {fun}(tab, \"t\");");
            let desc = compile("sources", log as usize, compact, &src(decls, &stmts))
                .unwrap_or_else(|| panic!("{what}: an array parameter does not compile"));
            let tab = desc.param_id("tab");
            check_one(&format!("{what}, the default"), desc, &|_| (), &first, log, &FREQS);
            check_one(
                &format!("{what}, a given array"),
                desc,
                &|model| model.set_real_array_param(tab, &flat(&second)),
                &second,
                log,
                &FREQS,
            );
            // one instance that is set up again, with what it keeps and afresh
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
            let flags = EvalFlags::ANALYSIS_NOISE | EvalFlags::CALC_NOISE;
            for (round, afresh) in [(0, false), (1, true), (2, false), (3, true)] {
                let pairs = if round % 2 == 0 { second } else { first };
                model.set_real_array_param(tab, &flat(&pairs));
                model.process_params()?;
                instance.setup_again(&model, desc.num_terminals, T, afresh)?;
                instance.eval(&model, &mut sim, flags);
                for f in FREQS {
                    instance.load_noise(&model, &mut sim, f);
                    let (got, exp) = (sim.read_noise(0), power(&pairs, log, f));
                    assert!(
                        close(got, exp, 1e-11),
                        "{what}, set-up {round} (afresh: {afresh}): at {f:e} Hz {got:e}, expected \
                         {exp:e}"
                    );
                }
            }

            // a pattern of parameters, and an array of integers
            let decls = "    parameter real p1 = 2e-18;\n    parameter real f2 = 10.0;\n    \
                         parameter integer it[0:3] = '{1, 2, 10, 4};";
            let stmts = format!(
                "        I(a, b) <+ 1e-3 * V(a, b) + {fun}('{{1.0, p1, f2, 2.0 * p1}}, \"p\");\n        \
                 I(c) <+ 1e-3 * V(c) + {fun}(it, \"i\");"
            );
            let desc = compile("sources", 2 + log as usize, compact, &src(decls, &stmts))
                .unwrap_or_else(|| panic!("{what}: a pattern of parameters does not compile"));
            let (p1, f2) = (desc.param_id("p1"), desc.param_id("f2"));
            // (p1, f2)
            for (p, f) in [(2e-18, 10.0), (5e-18, 10.0), (5e-18, 0.25), (1e-20, 1e6)] {
                let set = |model: &OsdiModel| {
                    model.set_real_param(p1, p);
                    model.set_real_param(f2, f);
                };
                let seen = look(desc, &set, AT, &FREQS);
                let noise = seen.noise.unwrap_or_else(|| panic!("{what}: fatal, {:?}", seen.said));
                for (&freq, got) in FREQS.iter().zip(&noise) {
                    let exp = [
                        power(&[(1.0, p), (f, 2.0 * p)], log, freq),
                        power(&[(1.0, 2.0), (10.0, 4.0)], log, freq),
                    ];
                    assert!(
                        got.len() == 2
                            && close(got[0], exp[0], 1e-11)
                            && close(got[1], exp[1], 1e-11),
                        "{what}, p1 = {p:e}, f2 = {f:e}: at {freq:e} Hz {got:?}, expected {exp:?}"
                    );
                }
            }

            // under a condition of a parameter and of the operating point; two calls with
            // one name; a call with a factor
            let decls = "    parameter integer sw = 1;";
            let stmts = format!(
                "        I(a, b) <+ 1e-3 * V(a, b);\n        if (sw > 0)\n            I(a, b) <+ \
                 {fun}({v1}, \"n\");\n        if (V(c) > 0.5)\n            I(a, b) <+ {fun}({v2}, \
                 \"n\");\n        I(c) <+ 1e-3 * V(c) + 3.0 * {fun}({v1}, \"k\");",
                v1 = vector(&first),
                v2 = vector(&second)
            );
            let desc = compile("sources", 4 + log as usize, compact, &src(decls, &stmts))
                .unwrap_or_else(|| panic!("{what}: calls under a condition do not compile"));
            let named: Vec<String> = sources(desc).into_iter().map(|source| source.0).collect();
            assert_eq!(named, ["n", "n", "k"], "{what}");
            let sw = desc.param_id("sw");
            for (on, vc) in [(1, 1.0), (0, 1.0), (1, 0.25), (0, 0.25)] {
                let set = |model: &OsdiModel| model.set_int_param(sw, on);
                let seen = look(desc, &set, [0.5, 0.125, vc], &FREQS);
                let noise = seen.noise.unwrap_or_else(|| panic!("{what}: fatal, {:?}", seen.said));
                for (&freq, got) in FREQS.iter().zip(&noise) {
                    let exp = [
                        if on > 0 { power(&first, log, freq) } else { 0.0 },
                        if vc > 0.5 { power(&second, log, freq) } else { 0.0 },
                        9.0 * power(&first, log, freq),
                    ];
                    assert!(
                        got.len() == 3 && (0..3).all(|i| close(got[i], exp[i], 1e-11)),
                        "{what}, sw = {on}, V(c) = {vc}: at {freq:e} Hz {got:?}, expected {exp:?}"
                    );
                }
            }

            // a call in an analog function, and a pattern with the temperature: the pairs
            // are those of the set-up for a temperature
            let decls = format!(
                "    analog function real hiss;\n        input u;\n        real u;\n        hiss = \
                 u * {fun}({v1}, \"h\");\n    endfunction",
                v1 = vector(&first)
            );
            let stmts = format!(
                "        I(a, b) <+ 1e-3 * V(a, b) + hiss(2.0);\n        I(c) <+ 1e-3 * V(c) + \
                 {fun}('{{1.0, 1e-20 * $temperature, 100.0, 2e-20 * $temperature}}, \"tt\");"
            );
            let desc = compile("sources", 6 + log as usize, compact, &src(&decls, &stmts))
                .unwrap_or_else(|| panic!("{what}: a call in a function does not compile"));
            let named: Vec<String> = sources(desc).into_iter().map(|source| source.0).collect();
            let place = |name: &str| {
                named.iter().position(|n| n == name).unwrap_or_else(|| panic!("{what}: {named:?}"))
            };
            let (h, tt) = (place("h"), place("tt"));
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
            for (temp, afresh) in [(T, false), (350.0, false), (250.0, true), (T, false)] {
                instance.setup_again(&model, desc.num_terminals, temp, afresh)?;
                instance.eval(&model, &mut sim, flags);
                let pairs = [(1.0, 1e-20 * temp), (100.0, 2e-20 * temp)];
                for f in FREQS {
                    instance.load_noise(&model, &mut sim, f);
                    let got = [sim.read_noise(h), sim.read_noise(tt)];
                    let exp = [4.0 * power(&first, log, f), power(&pairs, log, f)];
                    assert!(
                        close(got[0], exp[0], 1e-11) && close(got[1], exp[1], 1e-11),
                        "{what}, at {temp} K (afresh: {afresh}): at {f:e} Hz {got:?}, expected \
                         {exp:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

/// A module with a table is, at each frequency, the module that has `white_noise()` with
/// the power of the table there: the same sources between the same nodes with the same
/// densities, whatever the statements make of the noise.
pub fn twins() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let pairs = [(1.0, 2e-18), (1e3, 8e-18), (1e6, 1e-18)];
    let freqs = [0.1, 1.0, 30.0, 1e3, 2.5e4, 1e6, 1e8];
    // statements with {N} for each call of a noise function
    let shapes = [
        "I(a, b) <+ 1e-3 * V(a, b) + {N};",
        "V(a, b) <+ 50.0 * I(a, b) + {N};",
        "I(a, b) <+ 1e-3 * V(a, b) + V(c) * {N};\n        I(c) <+ 1e-3 * V(c);",
        "I(a, b) <+ 1e-3 * V(a, b) + ddt(1e-9 * {N});",
        "x = {N};\n        I(a, b) <+ 1e-3 * V(a, b) + x;\n        I(c) <+ 1e-3 * V(c) + 2.0 * x;",
        "I(a, b) <+ 1e-3 * V(a, b) + {N} - {N};",
        "I(a, b) <+ 1e-3 * V(a, b);\n        if (V(c) > 0.5)\n            I(a, b) <+ sqrt(V(c)) * {N};",
        "I(a, b) <+ 1e-3 * V(a, b) + {N};\n        I(c) <+ 1e-3 * V(c) + 2.0 * I(<a>);",
    ];
    for log in [false, true] {
        let table = format!("{}({}, \"n\")", function(log), vector(&pairs));
        for compact in [true, false] {
            for (k, shape) in shapes.iter().enumerate() {
                let what = format!("compact={compact} {}: {shape}", function(log));
                let text = src("", &format!("        {}", shape.replace("{N}", &table)));
                let desc = compile("twins", 4 * k + log as usize, compact, &text)
                    .unwrap_or_else(|| panic!("{what}: does not compile"));
                let white = "white_noise(pw, \"n\")";
                let text = src(
                    "    parameter real pw = 0.0;",
                    &format!("        {}", shape.replace("{N}", white)),
                );
                let twin = compile("twins", 4 * k + 2 + log as usize, compact, &text)
                    .unwrap_or_else(|| panic!("{what}: the twin does not compile"));
                assert_eq!(sources(desc), sources(twin), "{what}");
                let pw = twin.param_id("pw");
                // "Contributions to a branch flow quantity using the noise functions of 4.6.4
                // (white_noise, flicker_noise, and noise_table) shall have the noise power
                // multiplied by $mfactor" (6.3.6): three devices in parallel
                for mfactor in [1.0, 3.0] {
                    let devices = |desc: &'static OsdiDescriptor, model: &OsdiModel| {
                        model.set_real_param(desc.param_id("$mfactor"), mfactor)
                    };
                    for v in [AT, [0.5, 0.125, 0.25]] {
                        let what = format!("{what}, $mfactor = {mfactor}, V(c) = {}", v[2]);
                        let seen = look(desc, &|model| devices(desc, model), v, &freqs);
                        let noise =
                            seen.noise.unwrap_or_else(|| panic!("{what}: fatal, {:?}", seen.said));
                        for (&f, got) in freqs.iter().zip(&noise) {
                            let set = |model: &OsdiModel| {
                                devices(twin, model);
                                model.set_real_param(pw, power(&pairs, log, f))
                            };
                            let exp = look(twin, &set, v, &[f]).noise.expect("the twin has noise");
                            let exp = &exp[0];
                            assert!(
                                got.len() == exp.len()
                                    && got
                                        .iter()
                                        .zip(exp)
                                        .all(|(&got, &exp)| close(got, exp, 1e-11)),
                                "{what}: at {f:e} Hz {got:?}, the twin has {exp:?}"
                            );
                            // the first shape is a flow with the table and nothing else
                            if k == 0 {
                                let exp = mfactor * power(&pairs, log, f);
                                assert!(
                                    got.len() == 1 && close(got[0], exp, 1e-11),
                                    "{what}: at {f:e} Hz {got:?}, expected {exp:e}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// A call under a condition that depends on the solution, in one instance that is
/// evaluated at one operating point after the other, as in a sweep: the source has the
/// power of the table where the call is reached and none where it is not, whatever the
/// evaluation before had. Pairs that are no table are an error of the evaluation that
/// reaches the call, and of no other.
pub fn one_instance() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let pairs = [(1.0, 2e-18), (1e3, 8e-18), (1e6, 1e-18)];
    let freqs = [0.1, 1.0, 30.0, 1e3, 2.5e4, 1e6, 1e8];
    // V(c) of each evaluation: the call is reached above 0.5 V
    let vcs = [0.25, 1.0, 0.25, 0.75, 1.0, 0.0, 0.625];
    let vs: Vec<[f64; 3]> = vcs.iter().map(|&vc| [0.5, 0.125, vc]).collect();
    let file = write_file("one_instance", "pairs", "1 2e-18\n1e3 8e-18\n1e6 1e-18\n");
    let bad_file = write_file("one_instance", "bad", "1 2e-18\n1 8e-18\n");
    let on = "        I(a, b) <+ 1e-3 * V(a, b);\n        I(c) <+ 1e-3 * V(c);\n        if (V(c) > 0.5)\n";
    for log in [false, true] {
        let fun = function(log);
        // (the input of the call, a part of what the module says where it is no table)
        let inputs: [(String, Option<&str>); 6] = [
            (vector(&pairs), None),
            ("'{1.0, 2e-18, 1e3, pw, 1e6, 1e-18}".to_owned(), None),
            (format!("\"{}\"", file), None),
            ("'{1.0, 2e-18, 1.0, 8e-18}".to_owned(), Some("a frequency is there twice")),
            ("'{f1, 2e-18, 1e3, 8e-18}".to_owned(), Some("a frequency is negative")),
            (format!("\"{}\"", bad_file), Some("a frequency is there twice")),
        ];
        for compact in [true, false] {
            for (k, (input, part)) in inputs.iter().enumerate() {
                let what = format!("compact={compact} {fun}({input})");
                let decls = "    parameter real pw = 8e-18;\n    parameter real f1 = -1.0;";
                let stmts = format!("{on}            I(a, b) <+ {fun}({input}, \"n\");");
                let k = 2 * k + log as usize;
                let desc = compile("one_instance", k, compact, &src(decls, &stmts))
                    .unwrap_or_else(|| panic!("{what}: does not compile"));
                let seen = look_again(desc, &|_| (), &vs, &freqs);
                for ((&vc, seen), n) in vcs.iter().zip(&seen).zip(1..) {
                    let what = format!("{what}, evaluation {n} with V(c) = {vc}");
                    match (seen, part) {
                        (Ok(noise), None) => {
                            for (&f, got) in freqs.iter().zip(noise) {
                                let exp = if vc > 0.5 { power(&pairs, log, f) } else { 0.0 };
                                assert!(
                                    got.len() == 1 && close(got[0], exp, 1e-11),
                                    "{what}: at {f:e} Hz {got:?}, expected {exp:e}"
                                );
                            }
                        }
                        // the call is not reached: no error, and no noise
                        (Ok(noise), Some(_)) => assert!(
                            vc <= 0.5 && noise.iter().all(|got| got.iter().all(|&d| d == 0.0)),
                            "{what}: {noise:?}, expected a fatal error or no noise"
                        ),
                        (Err(said), Some(part)) => assert!(
                            vc > 0.5
                                && said.len() == 1
                                && said[0].contains(&format!("{fun},"))
                                && said[0].contains(part),
                            "{what}: the module says {said:?}, expected {part:?} where the \
                             call is reached"
                        ),
                        (Err(said), None) => panic!("{what}: a fatal error, {said:?}"),
                    }
                }
            }
        }
    }
    Ok(())
}

/// The file of 4.6.4.3
const STANDARD_FILE: &str = "# noise_table_input.tbl
# Example of input file format for noise_table
#
#  freq  pwr
1.0e0  1.657580e-23
1.0e1  3.315160e-23
1.0e2  6.636320e-23
1.0e3  1.326064e-22
1.0e4  2.652128e-22
1.0e5  5.304256e-22
1.0e6  1.060851e-21
# End of example input file.
";

const STANDARD_PAIRS: [(f64, f64); 7] = [
    (1.0e0, 1.657580e-23),
    (1.0e1, 3.315160e-23),
    (1.0e2, 6.636320e-23),
    (1.0e3, 1.326064e-22),
    (1.0e4, 2.652128e-22),
    (1.0e5, 5.304256e-22),
    (1.0e6, 1.060851e-21),
];

/// "When the input is a file name, the indicated file will contain the frequency / power
/// pairs. The file name argument shall be constant and will be either a string literal or a
/// string parameter." The file of the standard; pairs in any order with comments before and
/// after them, tabs, and lines that end as on Windows; a name that is a parameter; a file
/// that has other pairs at the next set-up.
pub fn files() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let mixed = [(100.0, 1e-18), (1.0, 2e-18), (1e4, 3e-18), (10.0, 4e-18)];
    let mixed_text = "# pairs in any order\r\n100.0\t1e-18 # a comment after a pair\r\n\r\n  1 \
                      2e-18\r\n1e4  \t 3.0E-18\r\n# between two pairs\r\n10.0 4e-18";
    let other = [(1.0, 6e-18), (1e3, 2e-18)];
    let freqs: Vec<f64> = FREQS.iter().copied().chain([2.5e4, 1e5, 4e5, 1e6]).collect();
    for log in [false, true] {
        let fun = function(log);
        for compact in [true, false] {
            let what = format!("compact={compact} {fun}");
            let tag = format!("{compact}_{log}");
            let standard = write_file("files", &format!("standard_{tag}"), STANDARD_FILE);
            let mixed_file = write_file("files", &format!("mixed_{tag}"), mixed_text);

            // the name in the call, with a name of the source and without one
            let stmts = format!(
                "        I(a, b) <+ 1e-3 * V(a, b) + {fun}(\"{standard}\", \"std\");\n        I(c) <+ \
                 1e-3 * V(c) + {fun}(\"{mixed_file}\");"
            );
            let desc = compile("files", log as usize, compact, &src("", &stmts))
                .unwrap_or_else(|| panic!("{what}: a file does not compile"));
            let named: Vec<String> = sources(desc).into_iter().map(|source| source.0).collect();
            assert_eq!(named, ["std", "unnamed1"], "{what}");
            assert_eq!(types(desc), [NOISE_TYPE_TABLE; 2], "{what}");
            let seen = look(desc, &|_| (), AT, &freqs);
            assert!(seen.said.is_empty(), "{what}: the module says {:?}", seen.said);
            let noise = seen.noise.unwrap_or_else(|| panic!("{what}: a fatal error"));
            for (&f, got) in freqs.iter().zip(&noise) {
                let exp = [power(&STANDARD_PAIRS, log, f), power(&mixed, log, f)];
                assert!(
                    got.len() == 2 && close(got[0], exp[0], 1e-11) && close(got[1], exp[1], 1e-11),
                    "{what}: at {f:e} Hz {got:?}, expected {exp:?}"
                );
            }

            // the name is a parameter; the file has other pairs at a later set-up
            let decls = format!("    parameter string fname = \"{standard}\";");
            let stmts = format!("        I(a, b) <+ 1e-3 * V(a, b) + {fun}(fname, \"f\");");
            let desc = compile("files", 2 + log as usize, compact, &src(&decls, &stmts))
                .unwrap_or_else(|| panic!("{what}: a name that is a parameter does not compile"));
            let fname = desc.param_id("fname");
            check_one(
                &format!("{what}, the default name"),
                desc,
                &|_| (),
                &STANDARD_PAIRS,
                log,
                &freqs,
            );
            let name = c_name(&mixed_file);
            let set = |model: &OsdiModel| model.set_str_param(fname, name);
            check_one(&format!("{what}, a given name"), desc, &set, &mixed, log, &freqs);
            let changing = file_name("files", &format!("changing_{tag}"));
            let name = c_name(&changing);
            let set = |model: &OsdiModel| model.set_str_param(fname, name);
            std::fs::write(&changing, "1 2e-18\n1e3 6e-18\n").unwrap();
            let before = [(1.0, 2e-18), (1e3, 6e-18)];
            check_one(&format!("{what}, a file"), desc, &set, &before, log, &freqs);
            std::fs::write(&changing, "1 6e-18\n1e3 2e-18\n").unwrap();
            check_one(
                &format!("{what}, the file with other pairs"),
                desc,
                &set,
                &other,
                log,
                &freqs,
            );
        }
    }
    Ok(())
}

/// Vectors and files that are no table of noise: a fatal error of the module at the
/// set-up, which names the function and what is wrong. "Each frequency value must be
/// unique." An instance that is set up with a table after one that is none has its noise.
pub fn bad_tables() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let good = [(1.0, 2e-18), (10.0, 4e-18)];
    // (f2, p2, a part of what the module says: None where the pairs are a table)
    let linear: [(f64, f64, Option<&str>); 7] = [
        (10.0, 4e-18, None),
        (1.0, 4e-18, Some("twice")),
        (1.0, 2e-18, Some("twice")),
        (-5.0, 4e-18, Some("negative")),
        (f64::INFINITY, 4e-18, Some("finite")),
        (10.0, f64::NAN, Some("finite")),
        // a negative power is passed on, as white_noise() passes one on
        (10.0, -4e-18, None),
    ];
    let log: [(f64, f64, Option<&str>); 7] = [
        (10.0, 4e-18, None),
        (1.0, 4e-18, Some("twice")),
        (-5.0, 4e-18, Some("a frequency is negative")),
        (0.0, 4e-18, Some("a frequency of 0 has no logarithm")),
        (10.0, -4e-18, Some("a negative power has no logarithm")),
        // at the lowest frequency as well
        (0.5, -4e-18, Some("a negative power has no logarithm")),
        // no power at all has no logarithm either, and is allowed
        (10.0, 0.0, None),
    ];
    for (is_log, sets) in [(false, &linear[..]), (true, &log[..])] {
        let fun = function(is_log);
        for compact in [true, false] {
            let decls = "    parameter real f2 = 10.0;\n    parameter real p2 = 4e-18;";
            let stmts = format!(
                "        I(a, b) <+ 1e-3 * V(a, b) + {fun}('{{1.0, 2e-18, f2, p2}}, \"t\");"
            );
            let desc = compile("bad", is_log as usize, compact, &src(decls, &stmts))
                .unwrap_or_else(|| panic!("compact={compact} {fun}: does not compile"));
            let (f2, p2) = (desc.param_id("f2"), desc.param_id("p2"));
            for &(f, p, part) in sets {
                let what = format!("compact={compact} {fun}, f2 = {f:e}, p2 = {p:e}");
                let set = |model: &OsdiModel| {
                    model.set_real_param(f2, f);
                    model.set_real_param(p2, p);
                };
                let seen = look(desc, &set, AT, &FREQS);
                match part {
                    None => {
                        let noise = seen
                            .noise
                            .unwrap_or_else(|| panic!("{what}: a fatal error, {:?}", seen.said));
                        assert!(seen.said.is_empty(), "{what}: the module says {:?}", seen.said);
                        for (&freq, got) in FREQS.iter().zip(&noise) {
                            let exp = power(&[(1.0, 2e-18), (f, p)], is_log, freq);
                            assert!(
                                close(got[0], exp, 1e-11),
                                "{what}: at {freq:e} Hz {got:?}, expected {exp:e}"
                            );
                        }
                    }
                    Some(part) => assert!(
                        seen.noise.is_none()
                            && seen.said.len() == 1
                            && seen.said[0].contains(&format!("{fun},"))
                            && seen.said[0].contains("module 'nt'")
                            && seen.said[0].contains(part),
                        "{what}: noise {:?}, the module says {:?}, expected a fatal error with \
                         {part:?}",
                        seen.noise,
                        seen.said
                    ),
                }
                // an instance with a table, after one without
                check_one(&format!("{what}, then a table"), desc, &|_| (), &good, is_log, &FREQS);
            }

            // files: (the text, a part of what the module says)
            let files: Vec<(&str, &str)> = vec![
                ("", "no pair"),
                ("# nothing but a comment\n\n", "no pair"),
                // "Each frequency / power pair shall be separated by a newline and the
                // numbers in the pair shall be separated by one or more spaces or tabs."
                (
                    "1 2e-18\n10 4e-18 7\n",
                    "line 2 has 3 columns, and a pair is a frequency and a power",
                ),
                (
                    "1 2e-18 7\n10 4e-18 7\n",
                    "line 1 has 3 columns, and a pair is a frequency and a power",
                ),
                ("1 2e-18\n10\n", "line 2 has 1 column, and a pair is a frequency and a power"),
                ("1\n10\n", "line 1 has 1 column, and a pair is a frequency and a power"),
                ("1 2e-18\n10 x\n", "line 2: 'x' is no number"),
                ("1 2e-18\n1e1 4e-18\n10 5e-18\n", "a frequency is there twice"),
                ("1 2e-18\n-10 4e-18\n", "a frequency is negative"),
                ("1 2e-18\n10 1e999\n", "a value is not a finite number"),
            ];
            let decls = "    parameter string fname = \"\";";
            let stmts = format!("        I(a, b) <+ 1e-3 * V(a, b) + {fun}(fname, \"f\");");
            let desc = compile("bad", 2 + is_log as usize, compact, &src(decls, &stmts))
                .unwrap_or_else(|| panic!("compact={compact} {fun}: a file does not compile"));
            let fname = desc.param_id("fname");
            let mut names: Vec<(String, &str)> = files
                .iter()
                .enumerate()
                .map(|(i, &(text, part))| {
                    (write_file("bad", &format!("{compact}_{is_log}_{i}"), text), part)
                })
                .collect();
            names.push((file_name("bad", "not_there"), "cannot be opened"));
            if is_log {
                let tag = format!("{compact}_log");
                names.push((
                    write_file("bad", &format!("{tag}_0"), "0 2e-18\n10 4e-18\n"),
                    "a frequency of 0 has no logarithm",
                ));
                names.push((
                    write_file("bad", &format!("{tag}_1"), "1 -2e-18\n10 4e-18\n"),
                    "a negative power has no logarithm",
                ));
                names.push((
                    write_file("bad", &format!("{tag}_2"), "1 2e-18\n10 -4e-18\n"),
                    "a negative power has no logarithm",
                ));
            } else {
                // under noise_table a frequency of 0 and a negative power are a table
                let fine: [(&str, [(f64, f64); 2]); 2] = [
                    ("0 2e-18\n10 4e-18\n", [(0.0, 2e-18), (10.0, 4e-18)]),
                    ("1 -2e-18\n10 4e-18\n", [(1.0, -2e-18), (10.0, 4e-18)]),
                ];
                for (i, (text, pairs)) in fine.iter().enumerate() {
                    let name = c_name(&write_file("bad", &format!("{compact}_fine_{i}"), text));
                    let set = |model: &OsdiModel| model.set_str_param(fname, name);
                    let what = format!("compact={compact} {fun}, a file with {text:?}");
                    check_one(&what, desc, &set, pairs, false, &FREQS);
                }
            }
            for (name, part) in &names {
                let what = format!("compact={compact} {fun}, the file {name}");
                let c = c_name(name);
                let seen = look(desc, &|model| model.set_str_param(fname, c), AT, &FREQS);
                assert!(
                    seen.noise.is_none()
                        && seen.said.len() == 1
                        && seen.said[0].contains(&format!("{fun},"))
                        && seen.said[0].contains(name.as_str())
                        && seen.said[0].contains(part),
                    "{what}: noise {:?}, the module says {:?}, expected a fatal error with {part:?}",
                    seen.noise,
                    seen.said
                );
            }
            let name = c_name(&write_file(
                "bad",
                &format!("{compact}_{is_log}_good"),
                "1 2e-18\n10 4e-18\n",
            ));
            let set = |model: &OsdiModel| model.set_str_param(fname, name);
            check_one(
                &format!("compact={compact} {fun}, a file after bad ones"),
                desc,
                &set,
                &good,
                is_log,
                &FREQS,
            );
        }
    }
    Ok(())
}

/// Calls that do not compile: an odd number of values, values that are no constants, an
/// array with two ranges, a name of the source that is no literal.
pub fn not_compiled() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // (declarations, the argument of the call)
    let cases = [
        ("", "'{1.0, 2e-18, 10.0}"),
        ("", "'{1.0}"),
        ("    parameter real odd[0:2] = '{1.0, 2e-18, 10.0};", "odd"),
        ("    parameter real two[0:1][0:1] = '{'{1.0, 2e-18}, '{10.0, 4e-18}};", "two"),
        ("", "'{1.0, V(c)}"),
        ("    real v[0:1];", "v"),
        ("", "'{1.0, 2e-18}, x"),
        ("", "'{\"a\", \"b\"}"),
        ("", "1.0"),
    ];
    for fun in ["noise_table", "noise_table_log"] {
        for (k, (decls, arg)) in cases.iter().enumerate() {
            let stmts = format!("        I(a, b) <+ 1e-3 * V(a, b) + {fun}({arg});");
            let k = 2 * k + (fun == "noise_table_log") as usize;
            for compact in [true, false] {
                assert!(
                    compile("not_compiled", k, compact, &src(decls, &stmts)).is_none(),
                    "compact={compact}: {fun}({arg}) compiles"
                );
            }
        }
    }
    Ok(())
}

/// "The noise functions are only active in small-signal noise analyses and return zero (0)
/// otherwise.": the value of a call is zero in an evaluation, whatever the analysis, and a
/// flow that has it is the flow without it.
pub fn other_analyses() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let pairs = [(1.0, 2.0), (10.0, 4.0)];
    for log in [false, true] {
        let stmts = format!(
            "        y = {}({}, \"t\");\n        I(a, b) <+ 1e-3 * V(a, b) + y;",
            function(log),
            vector(&pairs)
        );
        for compact in [true, false] {
            let what = format!("compact={compact} {}", function(log));
            let desc = compile("other", log as usize, compact, &src("", &stmts))
                .unwrap_or_else(|| panic!("{what}: does not compile"));
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
            for (node, v) in ["a", "b", "c"].into_iter().zip(AT) {
                sim.set_voltage(node, v);
            }
            let all = EvalFlags::CALC_OP | EvalFlags::CALC_RESIST_RESIDUAL | EvalFlags::CALC_NOISE;
            for analysis in [
                EvalFlags::ANALYSIS_DC | EvalFlags::ANALYSIS_STATIC,
                EvalFlags::ANALYSIS_TRAN,
                EvalFlags::ANALYSIS_AC,
                EvalFlags::ANALYSIS_NOISE,
            ] {
                sim.clear();
                instance.eval(&model, &mut sim, analysis | all);
                instance.load_dae(&model, &mut sim);
                let y = instance.real_opvar(&model, desc.opvar_id("y"));
                let flow = sim.read_residual("a").0;
                let exp = 1e-3 * (AT[0] - AT[1]);
                assert!(
                    y == 0.0 && close(flow, exp, 1e-14),
                    "{what}, {analysis:?}: y = {y:e}, the flow out of a is {flow:e}, expected 0 \
                     and {exp:e}"
                );
            }
        }
    }
    Ok(())
}

/// What a simulator has of the sources besides the density at a frequency: the type of
/// each (a table is neither white nor flicker noise), and the power and the exponent of
/// `load_noise_params`, which are those of the white and the flicker noise and nothing for
/// a table. A call without effect is no source.
pub fn descriptor() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let pairs = [(1.0, 2e-18), (10.0, 4e-18)];
    let stmts = format!(
        "        I(a, b) <+ 1e-3 * V(a, b) + white_noise(3e-18, \"w\") + noise_table({v}, \
         \"t\");\n        I(c) <+ 1e-3 * V(c) + flicker_noise(5e-18, 1.5, \"f\") + \
         noise_table_log({v}, \"l\");",
        v = vector(&pairs)
    );
    for compact in [true, false] {
        let what = format!("compact={compact}");
        let desc = compile("descriptor", 0, compact, &src("", &stmts))
            .unwrap_or_else(|| panic!("{what}: does not compile"));
        let named: Vec<String> = sources(desc).into_iter().map(|source| source.0).collect();
        assert_eq!(named, ["w", "t", "f", "l"], "{what}");
        assert_eq!(
            types(desc),
            [NOISE_TYPE_WHITE, NOISE_TYPE_TABLE, NOISE_TYPE_FLICKER, NOISE_TYPE_TABLE],
            "{what}"
        );
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        for (node, v) in ["a", "b", "c"].into_iter().zip(AT) {
            sim.set_voltage(node, v);
        }
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_NOISE | EvalFlags::CALC_NOISE);
        let (mut pwr, mut exp) = ([f64::NAN; 4], [f64::NAN; 4]);
        desc.load_noise_params(instance.data, model.data, pwr.as_mut_ptr(), exp.as_mut_ptr());
        assert_eq!(pwr, [3e-18, 0.0, 5e-18, 0.0], "{what}: the powers");
        assert_eq!(exp, [0.0, 0.0, 1.5, 0.0], "{what}: the exponents");
        for f in [0.5, 3.0, 100.0] {
            instance.load_noise(&model, &mut sim, f);
            let got: Vec<f64> = (0..4).map(|i| sim.read_noise(i)).collect();
            let want =
                [3e-18, power(&pairs, false, f), 5e-18 / f.powf(1.5), power(&pairs, true, f)];
            assert!(
                (0..4).all(|i| close(got[i], want[i], 1e-11)),
                "{what}: at {f:e} Hz {got:?}, expected {want:?}"
            );
        }
    }
    // a call that no evaluation reaches, and one whose value nothing reads, are no source
    let stmts = format!(
        "        I(a, b) <+ 1e-3 * V(a, b) + white_noise(3e-18, \"w\");\n        if (0)\n            \
         I(a, b) <+ noise_table({v}, \"never\");\n        x = noise_table_log({v}, \
         \"unread\");",
        v = vector(&pairs)
    );
    for compact in [true, false] {
        let what = format!("compact={compact}, calls without effect");
        let desc = compile("descriptor", 1, compact, &src("", &stmts))
            .unwrap_or_else(|| panic!("{what}: does not compile"));
        let named: Vec<String> = sources(desc).into_iter().map(|source| source.0).collect();
        assert_eq!(named, ["w"], "{what}");
        assert_eq!(types(desc), [NOISE_TYPE_WHITE], "{what}");
    }
    Ok(())
}

/// Many pairs with frequencies over fifteen decades and powers over twenty-four, in no
/// order, as an array parameter and in a file
pub fn sizes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const N: usize = 300;
    let pairs: Vec<(f64, f64)> = (0..N)
        .map(|i| {
            // 7 and 300 have no common factor: every place once
            let j = (i * 7) % N;
            let f = 10f64.powf(-3.0 + 15.0 * j as f64 / (N - 1) as f64);
            let p = 10f64.powf(-30.0 + 24.0 * ((j * 11) % N) as f64 / (N - 1) as f64);
            (f, p)
        })
        .collect();
    let mut freqs: Vec<f64> =
        (0..400).map(|i| 10f64.powf(-4.0 + 17.0 * i as f64 / 399.0)).collect();
    freqs.extend(pairs.iter().step_by(13).map(|pair| pair.0));
    let flat: Vec<f64> = pairs.iter().flat_map(|&(f, p)| [f, p]).collect();
    let text: String = pairs.iter().map(|(f, p)| format!("{f:?} {p:?}\n")).collect();
    let file = write_file("sizes", "many", &text);
    for log in [false, true] {
        let fun = function(log);
        let decls = format!("    parameter real big[0:{}] = '{{{}{{1.0}}}};", 2 * N - 1, 2 * N);
        let stmts = format!(
            "        I(a, b) <+ 1e-3 * V(a, b) + {fun}(big, \"p\");\n        I(c) <+ 1e-3 * V(c) + \
             {fun}(\"{file}\", \"f\");"
        );
        for compact in [true, false] {
            let what = format!("compact={compact} {fun}");
            let desc = compile("sizes", log as usize, compact, &src(&decls, &stmts))
                .unwrap_or_else(|| panic!("{what}: does not compile"));
            let big = desc.param_id("big");
            let seen = look(desc, &|model| model.set_real_array_param(big, &flat), AT, &freqs);
            let noise = seen.noise.unwrap_or_else(|| panic!("{what}: fatal, {:?}", seen.said));
            for (&f, got) in freqs.iter().zip(&noise) {
                let exp = power(&pairs, log, f);
                assert!(
                    got.len() == 2 && close(got[0], exp, 1e-10) && close(got[1], exp, 1e-10),
                    "{what}: at {f:e} Hz {got:?}, expected {exp:e}"
                );
            }
        }
    }
    Ok(())
}
