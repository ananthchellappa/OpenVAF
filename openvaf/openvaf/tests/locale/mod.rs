//! What a library reads and writes does not depend on the locale of the process.
//!
//! A program that loads a library may have set the locale of the process, as a host does
//! that calls `setlocale(LC_ALL, "")` (ngspice and VACASK started as programs do not). The
//! functions of the C library that turn a number into a text and a text into a number then
//! have the decimal point of that locale: `snprintf` writes 1.5 as `1,5`, and `strtod`
//! reads `1.5` as 1. A library converts by itself, so the same text is the same number, and
//! the same number the same text, in every process.
//!
//! The harness of these tests ([`locale_with`]) gives the test process a locale whose
//! decimal point is a comma, or one whose decimal point has two bytes: one of the machine
//! or, where it has none, a private one that `localedef` makes for the time of the test.
//! Its guard puts the locale of the process and `LOCPATH` back. A test says under which
//! locale it ran, and it says so where a locale cannot be made. The tests of this harness
//! run one after the other in one thread.

use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString, OsString};
use std::path::PathBuf;
use std::process::Command;
use std::thread;

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::file_tasks::{find, module, report};
use crate::load::{record_log, take_log, EvalFlags, EvalRetFlags, OsdiDescriptor, OsdiModel};
use crate::swrite::{load, Device, MODES};

/// Locales of glibc, macOS and Windows whose decimal point is a comma
pub(crate) const COMMA_LOCALES: &[&str] = &[
    "de_DE.UTF-8",
    "de_DE.utf8",
    "de_DE",
    "fr_FR.UTF-8",
    "fr_FR.utf8",
    "it_IT.UTF-8",
    "es_ES.UTF-8",
    "nl_NL.UTF-8",
    "pt_BR.UTF-8",
    "ru_RU.UTF-8",
    "sv_SE.UTF-8",
    "German_Germany.1252",
];

/// Locales of glibc whose decimal point is the Arabic decimal separator U+066B
pub(crate) const WIDE_LOCALES: &[&str] = &["ps_AF.UTF-8", "ps_AF.utf8", "ps_AF"];

/// The decimal point of a locale where it is no point
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Radix {
    /// A comma
    Comma,
    /// U+066B, which is two bytes in UTF-8
    Wide,
}

impl Radix {
    /// What the C library shows 1.5 as under a locale with this decimal point
    pub(crate) fn shown(self) -> &'static str {
        match self {
            Radix::Comma => "1,5",
            Radix::Wide => "1\u{66b}5",
        }
    }

    /// The locales of a machine that have this decimal point
    pub(crate) fn names(self) -> &'static [&'static str] {
        match self {
            Radix::Comma => COMMA_LOCALES,
            Radix::Wide => WIDE_LOCALES,
        }
    }

    /// The private locale that `localedef` makes where the machine has none of
    /// [`names`](Self::names): its source, its character map and its name
    fn private(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Radix::Comma => ("de_DE", "UTF-8", "de_DE.UTF-8"),
            Radix::Wide => ("ps_AF", "UTF-8", "ps_AF.UTF-8"),
        }
    }

    /// What it is called in a message
    fn described(self) -> &'static str {
        match self {
            Radix::Comma => "a decimal comma",
            Radix::Wide => "a decimal point of two bytes",
        }
    }
}

/// What the C library makes of 1.5 under the locale of the process: the text of `%g` and
/// the number that `%lg` reads from `1.5`
pub(crate) fn c_library() -> (String, f64) {
    let mut shown = [0u8; 16];
    let mut read = 0.0f64;
    // SAFETY: the block has 16 bytes, and the formats have one conversion each
    unsafe {
        libc::snprintf(shown.as_mut_ptr() as *mut c_char, shown.len(), c"%g".as_ptr(), 1.5f64);
        libc::sscanf(c"1.5".as_ptr(), c"%lg".as_ptr(), &mut read as *mut f64);
        (CStr::from_ptr(shown.as_ptr() as *const c_char).to_string_lossy().into_owned(), read)
    }
}

/// The name of the locale of the process
fn locale_name() -> CString {
    // SAFETY: the tests of this harness run one after the other in one thread, and the
    // text is copied before the next call
    unsafe { CStr::from_ptr(libc::setlocale(libc::LC_ALL, std::ptr::null())).to_owned() }
}

/// The locale of the process, what the C library makes of 1.5 under it, and `LOCPATH`
type LocaleState = (CString, (String, f64), Option<OsString>);

/// The state that the tests behind this one must find again
fn locale_state() -> LocaleState {
    (locale_name(), c_library(), std::env::var_os("LOCPATH"))
}

/// Puts the locale of the process and `LOCPATH` back when it is dropped, removes the folder
/// of the private locale, and checks that all of it is as before the test
pub(crate) struct Locale {
    /// The test, for what the guard says
    test: &'static str,
    before: LocaleState,
    /// The folder of the private locale, if the test made one
    folder: Option<PathBuf>,
}

impl Drop for Locale {
    fn drop(&mut self) {
        // SAFETY: the tests run one after the other in the main thread, and no thread of
        // a test runs while its locale is set or put back
        unsafe {
            libc::setlocale(libc::LC_ALL, self.before.0.as_ptr());
            if std::env::var_os("LOCPATH") != self.before.2 {
                match &self.before.2 {
                    Some(value) => std::env::set_var("LOCPATH", value),
                    None => std::env::remove_var("LOCPATH"),
                }
            }
        }
        let folder = match &self.folder {
            Some(folder) => {
                let _ = std::fs::remove_dir_all(folder);
                if folder.exists() {
                    "NOT removed"
                } else {
                    "removed"
                }
            }
            None => "not made",
        };

        // the tests behind this one see what the process had before
        let test = self.test;
        let now = locale_state();
        let (name, (shown, read), locpath) = &now;
        let (name0, (shown0, read0), locpath0) = &self.before;
        let state = format!(
            "the locale of the process is {name:?} (before the test: {name0:?}), LOCPATH is \
             {locpath:?} ({locpath0:?}), the C library shows 1.5 as {shown} ({shown0}) and \
             reads \"1.5\" as {read} ({read0}), the folder of the private locale is {folder}"
        );
        if now == self.before && folder != "NOT removed" {
            eprintln!("{test}: put back: {state}");
        } else if thread::panicking() {
            // a second panic would end the process and hide the first one
            eprintln!("{test}: NOT PUT BACK: {state}");
        } else {
            panic!("{test}: NOT PUT BACK: {state}");
        }
    }
}

/// Makes the first locale of `names` that the machine has and whose decimal point is that
/// of `radix` the locale of the process
fn set_locale<'a>(names: &[&'a str], radix: Radix) -> Option<&'a str> {
    let shown = radix.shown().as_bytes();
    let wanted_point = &shown[1..shown.len() - 1];
    for name in names {
        let wanted = CString::new(*name).unwrap();
        // SAFETY: as in `Locale::drop`; the point is read before the next call
        unsafe {
            if libc::setlocale(libc::LC_ALL, wanted.as_ptr()).is_null() {
                continue;
            }
            let point = CStr::from_ptr((*libc::localeconv()).decimal_point);
            if point.to_bytes() == wanted_point {
                return Some(name);
            }
        }
    }
    None
}

/// Gives the process a locale with the decimal point `radix` for the test `test`: the
/// first of [`Radix::names`] that the machine has, else the private one, which `localedef`
/// makes in a folder of its own under the folder of temporary files and which is found
/// through `LOCPATH`. The guard puts everything back. `Err` says why there is no such
/// locale; everything is put back by then.
pub(crate) fn locale_with(
    test: &'static str,
    radix: Radix,
) -> std::result::Result<(String, Locale), String> {
    let mut back = Locale { test, before: locale_state(), folder: None };
    if let Some(name) = set_locale(radix.names(), radix) {
        return Ok((format!("{name} (of the machine)"), back));
    }

    let (source, charmap, name) = radix.private();
    let folder =
        std::env::temp_dir().join(format!("openvaf_locale_{source}_{}", std::process::id()));
    back.folder = Some(folder.clone());
    std::fs::create_dir_all(&folder).map_err(|err| format!("{}: {err}", folder.display()))?;
    let made = Command::new("localedef")
        .args(["-i", source, "-f", charmap])
        .arg(folder.join(name))
        .output()
        .map_err(|err| format!("localedef could not be run: {err}"))?;
    // localedef gives 1 where it warned and made the locale: the files decide
    if !folder.join(name).join("LC_NUMERIC").is_file() {
        return Err(format!(
            "localedef -i {source} -f {charmap} made no locale ({}): {}",
            made.status,
            String::from_utf8_lossy(&made.stderr).trim()
        ));
    }
    // SAFETY: as in `Locale::drop`
    unsafe { std::env::set_var("LOCPATH", &folder) };
    match set_locale(&[name], radix) {
        Some(name) => {
            Ok((format!("{name} (private: made by localedef, found through LOCPATH)"), back))
        }
        None => Err(format!(
            "the locale {name} that localedef made in {} is not found through LOCPATH, or its \
             decimal point is not {:?}",
            folder.display(),
            &radix.shown()[1..radix.shown().len() - 1]
        )),
    }
}

/// Gives the process a locale whose decimal point is a comma (see [`locale_with`])
pub(crate) fn comma_locale(test: &'static str) -> std::result::Result<(String, Locale), String> {
    locale_with(test, Radix::Comma)
}

/// The locale of the test process as it is (the C locale), a locale with a decimal comma
/// and one whose decimal point has two bytes
pub(crate) const LOCALES: [Option<Radix>; 3] = [None, Some(Radix::Comma), Some(Radix::Wide)];

/// Runs `run` under each locale of `locales`, with the number of the locale and its name.
/// The C library is asked first what it makes of 1.5 there. A locale that cannot be made
/// is said and left out.
pub(crate) fn under_locales(
    test: &'static str,
    locales: &[Option<Radix>],
    run: &mut dyn FnMut(usize, &str) -> Result<()>,
) -> Result<()> {
    for (number, radix) in locales.iter().enumerate() {
        let Some(radix) = *radix else {
            let (shown, read) = c_library();
            assert_eq!((shown.as_str(), read), ("1.5", 1.5), "{test}: the test process");
            eprintln!("{test}: under the locale of the test process ({:?})", locale_name());
            run(number, "C")?;
            continue;
        };
        let (name, _back) = match locale_with(test, radix) {
            Ok(found) => found,
            Err(why) => {
                eprintln!(
                    "{test}: SKIPPED under a locale with {}: this machine has none (looked for \
                     {}), and a private one could not be made: {why}",
                    radix.described(),
                    radix.names().join(", ")
                );
                continue;
            }
        };
        let (shown, read) = c_library();
        eprintln!(
            "{test}: under the locale {name} the C library shows 1.5 as {shown} and reads \
             \"1.5\" as {read}"
        );
        assert_eq!((shown.as_str(), read), (radix.shown(), 1.0), "{test}: the locale {name}");
        run(number, &name)?;
    }
    Ok(())
}

/// Writes the file `name` of the test `test` among the temporary files and returns its
/// name, as a string parameter takes it
fn data_file(test: &str, name: &str, text: &str) -> Result<&'static CStr> {
    let path = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join(format!("openvaf_{test}_{name}.dat"))
        .as_str()
        .replace('\\', "/");
    std::fs::write(&path, text)?;
    Ok(Box::leak(CString::new(path)?.into_boxed_c_str()))
}

/// A table of one input in a file, and the pairs of a noise table in a file
const READ_TABLE: &str =
    "    parameter string f = \"\";\n    (* desc = \"t\" *) real y;\n    analog \
                          begin\n        y = $table_model(V(p, n), f, \"1E\");\n        I(p, n) <+ \
                          1e-3 * y;\n    end\n";
const READ_NOISE: &str =
    "    parameter string f = \"\";\n    analog begin\n        I(p, n) <+ 1e-3 * \
                          V(p, n) + noise_table(f, \"nt\");\n    end\n";
/// Their files: numbers that have a point
const TABLE_FILE: &str = "# x y\n0.25 1.5\n0.75 2.5\n1.25 0.125\n";
const NOISE_FILE: &str = "# frequency power\n1.5 2.5e-18\n10.5 4.5e-18\n";

/// Sets an instance of `desc` up and evaluates it at each potential of `volts`: the output
/// variable `y` (if `with_y`) at each, then the density of the first noise source at each
/// frequency of `freqs`. `Err` if the set-up fails or an evaluation ends with a fatal error.
fn look(
    desc: &'static OsdiDescriptor,
    params: &dyn Fn(&OsdiModel),
    with_y: bool,
    volts: &[f64],
    freqs: &[f64],
) -> Result<Vec<f64>> {
    let mut dev = Device::new(desc, "xs", params)?;
    let mut vals = Vec::new();
    for &volts in volts {
        dev.sim.set_voltage("p", volts);
        let flags = EvalFlags::ANALYSIS_NOISE | EvalFlags::CALC_OP;
        if dev.instance.eval(&dev.model, &mut dev.sim, flags) != EvalRetFlags::empty() {
            return Err(format!("the evaluation at {volts} V does not return 0").into());
        }
        if with_y {
            vals.push(dev.real("y"));
        }
    }
    for &freq in freqs {
        dev.instance.load_noise(&dev.model, &mut dev.sim, freq);
        vals.push(dev.sim.read_noise(0));
    }
    Ok(vals)
}

/// The numbers of a table file and of a noise-table file are read as they are written,
/// with a point, whatever the locale of the process is: under the C locale, under a locale
/// with a decimal comma and under one whose decimal point has two bytes the look-up at a
/// sample and between two samples gives the same values, bit for bit, and they are the
/// values worked out by hand. Each locale reads files of its own: a library reads a file
/// once for a name and its bytes.
pub fn table_read() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TEST: &str = "locale_table_read";
    let text = module("lt_table", READ_TABLE) + &module("lt_noise", READ_NOISE);
    let mut loaded = Vec::new();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate() {
        let (libs, _) = load(TEST, &text, mode)?;
        loaded.push((mode, flag, find(libs, "lt_table")?, find(libs, "lt_noise")?));
    }
    // y at 0.75 V (a sample), 0.5 V and 1 V (half way between two samples)
    let table_hand = [2.5, 2.0, 1.3125];
    // the density at the two pairs, half way between them, below and above them
    let noise_hand = [2.5e-18, 4.5e-18, 3.5e-18, 2.5e-18, 4.5e-18];
    let (mut wrong, mut count) = (Vec::new(), 0);
    // what a module has in each mode under the first locale
    let mut first: HashMap<(usize, &str), Vec<u64>> = HashMap::new();
    under_locales(TEST, &LOCALES, &mut |number, name| {
        let before = wrong.len();
        for &(mode, flag, table, noise) in &loaded {
            let cases: [(&str, _, &str, bool, &[f64], &[f64], &[f64]); 2] = [
                ("lt_table", table, TABLE_FILE, true, &[0.75, 0.5, 1.0], &[], &table_hand),
                (
                    "lt_noise",
                    noise,
                    NOISE_FILE,
                    false,
                    &[0.25],
                    &[1.5, 10.5, 6.0, 0.5, 100.0],
                    &noise_hand,
                ),
            ];
            for (module, desc, file, with_y, volts, freqs, hand) in cases {
                let what = format!("{module}{flag}, {name}");
                let file = data_file(TEST, &format!("{module}_{number}_{mode}"), file)?;
                let params = |model: &OsdiModel| model.set_str_param(desc.param_id("f"), file);
                record_log();
                let found = look(desc, &params, with_y, volts, freqs);
                let said: Vec<String> = take_log().into_iter().map(|msg| msg.msg).collect();
                count += 2;
                let found = match found {
                    Ok(found) if said.is_empty() => found,
                    found => {
                        wrong.push(format!(
                            "{what}: no values ({:?}), the module says {said:?}",
                            found.err()
                        ));
                        continue;
                    }
                };
                let close = found.len() == hand.len()
                    && found.iter().zip(hand).all(|(a, b)| (a - b).abs() <= 1e-12 * b.abs());
                if !close {
                    wrong.push(format!("{what}:\n   found {found:?}\n by hand {hand:?}"));
                }
                let bits: Vec<u64> = found.iter().map(|val| val.to_bits()).collect();
                if *first.entry((mode, module)).or_insert_with(|| bits.clone()) != bits {
                    wrong.push(format!("{what}: {found:?} are not the values of the first locale"));
                }
            }
        }
        eprintln!("{TEST}: under {name}: {} checks differ", wrong.len() - before);
        Ok(())
    })?;
    report(&wrong, count);
    Ok(())
}

/// What a text in a file is
#[derive(Debug, Clone, Copy)]
enum Form {
    /// This number
    Is(f64),
    /// No number: the file is refused with the text in the message
    No,
    /// A number that a double does not hold: the file is refused for that
    NotFinite,
}
use Form::{Is, No, NotFinite};

/// Texts that stand where a file has a number, and what each is today under the C locale
/// (written by hand; a number is the double nearest to the text)
const FORMS: &[(&str, Form)] = &[
    // a sign, digits with a point among them or without one, an exponent
    ("1.5", Is(1.5)),
    ("+1.5", Is(1.5)),
    ("-1.5", Is(-1.5)),
    ("42", Is(42.0)),
    ("5.", Is(5.0)),
    (".5", Is(0.5)),
    ("+.5", Is(0.5)),
    ("-.5e-1", Is(-0.05)),
    ("1e5", Is(100000.0)),
    ("1E5", Is(100000.0)),
    ("1.e3", Is(1000.0)),
    ("1e+05", Is(100000.0)),
    ("2.5E-03", Is(0.0025)),
    ("007.50", Is(7.5)),
    ("0.1", Is(0.1)),
    ("1e23", Is(1e23)),
    ("9007199254740993", Is(9007199254740992.0)),
    // zero with its sign, the smallest and the largest numbers
    ("0", Is(0.0)),
    ("-0", Is(-0.0)),
    ("-0.0e5", Is(-0.0)),
    ("1e-999", Is(0.0)),
    ("-1e-999", Is(-0.0)),
    ("4.9e-324", Is(5e-324)),
    ("2.4703282292062328e-324", Is(5e-324)),
    ("2.4703282292062327e-324", Is(0.0)),
    ("2.2250738585072011e-308", Is(2.225073858507201e-308)),
    ("1.7976931348623157e308", Is(f64::MAX)),
    ("1.7976931348623158e308", Is(f64::MAX)),
    ("1.7976931348623159e308", NotFinite),
    ("1e999", NotFinite),
    ("-1e999", NotFinite),
    // the middle between 1 and the next double, and a little above it
    ("1.00000000000000011102230246251565404236316680908203125", Is(1.0)),
    ("1.000000000000000111022302462515654042363166809082031250001", Is(1.0000000000000002)),
    // no digit
    ("+", No),
    ("-", No),
    (".", No),
    ("+.", No),
    ("e5", No),
    (".e5", No),
    ("-.e5", No),
    // an exponent letter without a digit
    ("1e", No),
    ("1E", No),
    ("1e+", No),
    ("1e-", No),
    ("1.5e", No),
    // a scale factor, a unit, a comma
    ("1.5m", No),
    ("1.5k", No),
    ("1K", No),
    ("2.0V", No),
    ("1,5", No),
    ("1,5e3", No),
    // hexadecimal numbers, inf and nan as C reads them
    ("0x10", No),
    ("0X1P3", No),
    ("0x1.8p1", No),
    ("inf", No),
    ("-inf", No),
    ("INF", No),
    ("infinity", No),
    ("nan", No),
    ("NaN", No),
    ("-nan", No),
    ("nan(1)", No),
    // the rest
    ("1_000", No),
    ("1d3", No),
    ("--1", No),
    ("+-1", No),
    ("1.5.2", No),
    ("1e5.5", No),
    ("1e5e5", No),
    ("1.5f", No),
    ("1\u{66b}5", No),
];

/// Each form of a number that a table file may have, and each text that is none, is today
/// what [`FORMS`] says: the same texts are numbers, the same are refused with the same
/// message, and a number has the same bits. Also a number of 63 characters, which is the
/// longest, and one of 64; tabs, a form feed and a vertical tab between two numbers and a
/// carriage return behind the line; a blank within a number. The text stands as the power
/// of the first pair of a noise table, which the module gives back as it is at a frequency
/// below that pair. Under the C locale, a locale with a decimal comma and one whose decimal
/// point has two bytes, with `-s` and without.
pub fn table_forms() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const TEST: &str = "locale_table_forms";
    let text = module(
        "lt_forms",
        "    parameter string fq = \"\";\n    analog begin\n        I(p, n) <+ 1e-3 * V(p, n) + \
         noise_table(fq, \"nt\");\n    end\n",
    );
    let mut loaded = Vec::new();
    for (mode, (flag, ..)) in MODES.into_iter().enumerate().take(2) {
        loaded.push((mode, flag, find(load(TEST, &text, mode)?.0, "lt_forms")?));
    }
    // the file of a form, the form as a message shows it, and what it is
    let mut files: Vec<(String, String, Form)> = FORMS
        .iter()
        .map(|&(form, is)| {
            let shown: String =
                form.bytes().map(|c| if c.is_ascii_graphic() { c as char } else { '?' }).collect();
            (format!("1 {form}\n2 0\n"), shown, is)
        })
        .collect();
    let longest = format!("{}1.5", "0".repeat(60));
    let too_long = format!("{}1.5", "0".repeat(61));
    assert_eq!((longest.len(), too_long.len()), (63, 64));
    files.push((format!("1 {longest}\n2 0\n"), longest.clone(), Is(1.5)));
    files.push((format!("1 {too_long}\n2 0\n"), "0".repeat(40), No));
    files.push(("1\t \u{b}\u{c}2.5\r\n2 0\r\n".to_owned(), "2.5".to_owned(), Is(2.5)));
    let (mut wrong, mut count) = (Vec::new(), 0);
    under_locales(TEST, &LOCALES, &mut |number, name| {
        let before = wrong.len();
        for &(mode, flag, desc) in &loaded {
            let mut check = |file: &str, hand: std::result::Result<u64, String>| -> Result<()> {
                // one file for a locale and a mode: its bytes are those of the form
                let pairs = data_file(TEST, &format!("pairs_{number}_{mode}"), file)?;
                let params = |model: &OsdiModel| model.set_str_param(desc.param_id("fq"), pairs);
                record_log();
                let found = look(desc, &params, false, &[0.25], &[0.5]);
                let said: Vec<String> = take_log().into_iter().map(|msg| msg.msg).collect();
                let same = match (&found, &hand) {
                    (Ok(found), Ok(hand)) => said.is_empty() && found[0].to_bits() == *hand,
                    (Err(_), Err(part)) => said.len() == 1 && said[0].contains(part.as_str()),
                    _ => false,
                };
                if !same {
                    wrong.push(format!(
                        "lt_forms{flag}, {name}, the file {file:?}:\n   found {:?}, the module \
                         says {said:?}\n by hand {}",
                        found.map(|vals| format!("{:e} ({:#018x})", vals[0], vals[0].to_bits())),
                        match &hand {
                            Ok(bits) => format!("{:e} ({bits:#018x})", f64::from_bits(*bits)),
                            Err(part) => format!("a fatal error with {part:?}"),
                        }
                    ));
                }
                count += 1;
                Ok(())
            };
            for (file, shown, is) in &files {
                let hand = match is {
                    Is(val) => Ok(val.to_bits()),
                    No => Err(format!("line 1: '{shown}' is no number")),
                    NotFinite => Err("a value is not a finite number".to_owned()),
                };
                check(file, hand)?;
            }
            // a blank within a number makes two of it
            check("1 2. 5\n2 0\n", Err("line 1 has 3 columns".to_owned()))?;
        }
        eprintln!("{TEST}: under {name}: {} checks differ", wrong.len() - before);
        Ok(())
    })?;
    report(&wrong, count);
    Ok(())
}
