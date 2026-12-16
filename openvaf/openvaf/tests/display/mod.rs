//! The display tasks: the messages a module passes to the log function of the simulator.
//!
//! [`formats`] evaluates one module on the mock simulator and compares every message with the
//! text the format specifications of the LRM (Verilog-AMS 2023, 9.4.3) ask for. [`widths`]
//! does the same for a field width in an integer or string format (`%0d` is in the example
//! of 3.4.8), for a comparison as an argument without a format and for a null argument.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, record_log, take_log, EvalFlags, LOG_LVL_DISPLAY};

const FORMATS_SRC: &str = r#"`include "disciplines.vams"
module display_formats(in, out);
    inout in, out;
    electrical in, out;
    parameter integer n = 5;
    parameter string tag = "abc";
    integer k;
    analog begin
        // arguments that depend on parameters only
        $strobe("p: %b %B %h %H %o %d %c %s %% %m", n, 9, 255, 255, 8, -3, 65, tag);
        // arguments that depend on a voltage
        k = (V(in) > 0.5) ? 6 : 0;
        $strobe("v: %b|%b|%b|%d", k, k + 1, -k - 1, k);
        $strobe("r: %g %.3f %e", V(in), V(in), V(in));
        // engineering notation: no scale factor for 0 and 1 to 999, T above, a below
        $strobe("e: %r|%r|%r|%r|%r|%r|%r|%r|%r|%r|%.2r",
                0.0, 1.0, 999.0, 1e3, 4.7e-3, -2e-3, 1e-10, 3.3e12, 5e15, 1e-23, 4.7e3);
        $strobe("w: %r|%.3r", V(in) * 1e-6, -V(in));
        $strobe("no arguments");
        I(out) <+ V(in);
    end
endmodule
"#;

/// The integer formats, with `%b` among other arguments, for 0 and for a negative value, and
/// the engineering notation `%r` across and beyond the range of its scale factors
pub fn formats() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_display_formats_{compact}_test.va"));
        std::fs::write(&root_file, FORMATS_SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = &libs[0];
        assert_eq!(unsafe { osdi_str(desc.name) }, "display_formats");

        // the messages of the setup of the instance and of two evaluations
        record_log();
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for vin in [0.25, 0.75] {
            sim.set_voltage("in", vin);
            sim.clear();
            let ret = instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
            assert!(ret.is_empty(), "compact={compact}: eval returned {ret:?}");
        }
        let log = take_log();
        assert!(log.iter().all(|msg| msg.lvl == LOG_LVL_DISPLAY), "compact={compact}: {log:?}");

        let all_ones = "1".repeat(32);
        let expected = [
            // %b prints no leading zeros, 0 is "0"
            "p: 101 1001 ff FF 10 -3 A abc % display_formats\n".to_owned(),
            format!("v: 0|1|{all_ones}|0\n"),
            format!("v: 110|111|{}001|6\n", "1".repeat(29)),
            "r: 0.25 0.250 2.500000e-01\n".to_owned(),
            "r: 0.75 0.750 7.500000e-01\n".to_owned(),
            // %r is %f of the scaled value followed by the scale factor (a space for none)
            concat!(
                "e: 0.000000 |1.000000 |999.000000 |1.000000k|4.700000m|-2.000000m|",
                "100.000000p|3.300000T|5000.000000T|0.000010a|4.70k\n"
            )
            .to_owned(),
            "w: 250.000000n|-250.000m\n".to_owned(),
            "w: 750.000000n|-750.000m\n".to_owned(),
            "no arguments\n".to_owned(),
        ];
        for msg in &expected {
            assert!(
                log.iter().any(|logged| &logged.msg == msg),
                "compact={compact}: no message {msg:?} among {log:#?}"
            );
        }
        // nothing but these texts (a message may come once per evaluation)
        for logged in &log {
            assert!(expected.contains(&logged.msg), "compact={compact}: unexpected {logged:?}");
        }
    }
    Ok(())
}

const WIDTHS_SRC: &str = r#"`include "disciplines.vams"
module display_widths(in, out);
    inout in, out;
    electrical in, out;
    parameter integer n = 5;
    parameter string tag = "abc";
    integer k;
    real x;
    analog begin
        x = V(in);
        k = (V(in) > 0.5) ? 42 : -7;
        // %0d is the minimum width, which is what %d prints
        $strobe("m: %0d|%d|%0h|%0H|%0o|%0b|%0c|%0s|", k, k, 255, 255, 8, n, 65, tag);
        // a field width: to the right, to the left with -, filled with zeros with 0
        $strobe("w: %5d|%-5d|%05d|%-05d|%4h|%-4H|%04o|", k, k, k, k, 255, 255, 8);
        $strobe("b: %6b|%-6b|%06b|%2b|%02b|", n, n, n, n, n);
        // a character and a string are never filled with zeros
        $strobe("s: %6s|%-6s|%06s|%2s|%3c|%-3c|%03c|", tag, tag, tag, tag, 65, 65, 65);
        // a comparison and a logical value are the integers 1 and 0
        $strobe("c:", x > 0.5, x > 0.5 && k == 42, !k, 1 == 2);
        $strobe("f: %d|%3d|%-3d|%g", x > 0.5, !(x > 0.5), k != 42, x > 0.5);
        // a null argument is one space
        $strobe("n:", k, , k, ,, "end");
        I(out) <+ V(in);
    end
endmodule
"#;

/// A field width in the integer and string formats, a comparison without a format and
/// null arguments
pub fn widths() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_display_widths_{compact}_test.va"));
        std::fs::write(&root_file, WIDTHS_SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = &libs[0];
        assert_eq!(unsafe { osdi_str(desc.name) }, "display_widths");

        record_log();
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for vin in [0.25, 0.75] {
            sim.set_voltage("in", vin);
            sim.clear();
            let ret = instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
            assert!(ret.is_empty(), "compact={compact}: eval returned {ret:?}");
        }
        let log = take_log();
        assert!(log.iter().all(|msg| msg.lvl == LOG_LVL_DISPLAY), "compact={compact}: {log:?}");

        let expected = [
            // V(in) = 0.25: k is -7
            "m: -7|-7|ff|FF|10|101|A|abc|\n",
            "w:    -7|-7   |-0007|-7   |  ff|FF  |0010|\n",
            "c: 0 0 0 0\n",
            "f: 0|  1|1  |0\n",
            "n: -7 -7  end\n",
            // V(in) = 0.75: k is 42
            "m: 42|42|ff|FF|10|101|A|abc|\n",
            "w:    42|42   |00042|42   |  ff|FF  |0010|\n",
            "c: 1 1 0 0\n",
            "f: 1|  0|0  |1\n",
            "n: 42 42  end\n",
            // these two depend on the parameters only: printed once, at the setup
            "b:    101|101   |000101|101|101|\n",
            "s:    abc|abc   |   abc|abc|  A|A  |  A|\n",
        ];
        for msg in expected {
            assert!(
                log.iter().any(|logged| logged.msg == msg),
                "compact={compact}: no message {msg:?} among {log:#?}"
            );
        }
        // each text once, and nothing but these texts
        assert_eq!(log.len(), expected.len(), "compact={compact}: {log:#?}");
        for logged in &log {
            assert!(
                expected.contains(&logged.msg.as_str()),
                "compact={compact}: unexpected {logged:?}"
            );
        }
    }
    Ok(())
}

const FILE_LINE_SRC: &str = r#"`include "disciplines.vams"
`define WHERE(tag) $strobe("%s at %s:%d", tag, `__FILE__, `__LINE__)
module file_line(in, out);
    inout in, out;
    electrical in, out;
    parameter integer line = `__LINE__;
    parameter string file = `__FILE__;
    integer n;
    analog begin
        `WHERE("first");
        n = `__LINE__;
        `include "openvaf_file_line_included.vams"
        $strobe("%d %d %s", line, n,
            file);
        `WHERE(
            "last");
        I(in, out) <+ `__LINE__ * V(in, out);
    end
endmodule
"#;

const FILE_LINE_INCLUDED: &str = r#"// a file that is included in an analog block
$strobe("%s:%d", `__FILE__, `__LINE__);
"#;

// "`__FILE__ expands to the name of the current input file, in the form of a string literal.
// This is the path by which a tool opened the file, not the short name specified in `include
// or as a tool's input file name argument." "`__LINE__ expands to the current input line
// number, in the form of a simple decimal number." "An `include directive changes the
// expansions of `__FILE__ and `__LINE__ to correspond to the included file." (Verilog-AMS
// 2023, 10.7)
//
// Before, each was "macro '`__FILE__' has not been declared".
pub fn file_and_line() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let included = tmp_dir.join("openvaf_file_line_included.vams");
    std::fs::write(&included, FILE_LINE_INCLUDED)?;
    let opened = |path: &Utf8PathBuf| -> Result<String> {
        Ok(std::fs::canonicalize(path)?.to_str().expect("the path is UTF-8").to_owned())
    };
    let included = opened(&included)?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_file_line_{compact}_test.va"));
        std::fs::write(&root_file, FILE_LINE_SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = &libs[0];
        assert_eq!(unsafe { osdi_str(desc.name) }, "file_line");
        let file = opened(&root_file)?;

        record_log();
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("in", 0.5);
        sim.clear();
        let ret = instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
        assert!(ret.is_empty(), "compact={compact}: eval returned {ret:?}");
        instance.load_dae(&model, &mut sim);
        let log: Vec<String> = take_log().into_iter().map(|msg| msg.msg).collect();
        let expected = [
            // the text of a macro is read where the macro is called
            format!("first at {file}:10\n"),
            format!("{included}:2\n"),
            // "(but `__LINE__ is then incremented by one as processing moves to the line
            // after the `include)"
            format!("6 11 {file}\n"),
            // a call over two lines: the line of its name
            format!("last at {file}:15\n"),
        ];
        assert_eq!(log, expected, "compact={compact}");
        // the number is one of an expression
        assert_eq!(sim.read_residual("in").0, 17.0 * 0.5, "compact={compact}");
    }
    Ok(())
}
