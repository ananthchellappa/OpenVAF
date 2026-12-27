//! `$table_model()` with the data in a file (Verilog-AMS 2023, 9.21.1).
//!
//! "A table of M dependent variables of dimension N are laid out in N+M columns in the
//! file, with the independent variables appearing in the first N columns followed by the
//! dependent variables in the remaining M columns." "Each sample point is separated by a
//! newline and each column is separated by one or more spaces or tabs.", a comment goes
//! from a `#` to the end of its line, "They may appear anywhere in the file. Blank lines
//! are ignored. The numbers shall be real or integer."
//!
//! The module reads the file itself, at the first call of an instance: "The state of the
//! data source is captured on the first call to the table model function. Any change
//! after this point is ignored." What a module has for the samples of a file is compared
//! with the look-up of the tests for the same samples (see the module above).

use std::ffi::{CStr, CString};
use std::iter::zip;

use super::*;

/// The name of the file `name` of the test `test`, among the temporary files
fn file_name(test: &str, name: &str) -> String {
    let dir = Utf8PathBuf::try_from(std::env::temp_dir()).unwrap();
    dir.join(format!("openvaf_table_file_{test}_{name}.dat")).as_str().replace('\\', "/")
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

/// The samples as the lines of a file, with a blank between two columns
fn lines(rows: &[Vec<f64>]) -> String {
    rows.iter()
        .map(|row| {
            let nums: Vec<String> = row.iter().map(|v| format!("{v:?}")).collect();
            nums.join(" ") + "\n"
        })
        .collect()
}

/// The columns `cols` of each sample
fn select(rows: &[Vec<f64>], cols: &[usize]) -> Vec<Vec<f64>> {
    rows.iter().map(|row| cols.iter().map(|&col| row[col]).collect()).collect()
}

/// `y = $table_model(inputs, "file", "ctrl");`. `rows` are the samples that the call reads
/// from the file, and `plain` is the control string for them: without the sub-strings of
/// the columns that are ignored and without the selector.
fn file_case(
    inputs: &[Input],
    file: &str,
    ctrl: Option<&str>,
    rows: &[Vec<f64>],
    plain: Option<&str>,
) -> Case {
    let mut args: Vec<String> = inputs.iter().map(|input| input.0.to_owned()).collect();
    args.push(format!("\"{file}\""));
    if let Some(ctrl) = ctrl {
        args.push(format!("\"{ctrl}\""));
    }
    Case {
        decls: String::new(),
        stmts: format!("y = $table_model({});", args.join(", ")),
        value: expected(inputs, rows, plain),
    }
}

/// The samples of the example of 9.21.1 with the values of [`hill`]
fn hill_rows() -> Vec<Vec<f64>> {
    isolines_of_the_standard(hill)
}

/// Samples of three inputs z, y and x on a grid, with a value that is no polynomial
fn grid_rows() -> Vec<Vec<f64>> {
    let mut rows = Vec::new();
    for z in [-1.0, 0.0, 1.5, 2.0] {
        for y in [0.0, 0.5, 1.0] {
            for x in [1.0, 2.0, 4.0] {
                rows.push(vec![z, y, x, hill(x, y) * (1.0 + 0.3 * z) + 0.1 * z * z]);
            }
        }
    }
    rows
}

/// The potentials for three inputs: c for z, b for y and a for x, within the samples, on
/// them and beyond them
fn three_input_points() -> Vec<[f64; 3]> {
    let mut points = Vec::new();
    for a in [0.5, 1.0, 2.5, 5.0] {
        for b in [-0.2, 0.25, 0.5, 0.8, 1.25] {
            for c in [-1.5, -0.25, 0.0, 0.7, 1.75, 2.5] {
                points.push([a, b, c]);
            }
        }
    }
    points
}

/// One input: the samples of a file are looked up as those of arrays are, with every way
/// to interpolate and to go on beyond the ends
pub fn one_input() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let file = write_file("one_input", "samples", &lines(&rows));
    let ctrls = [
        None,
        Some(""),
        Some("1"),
        Some("D"),
        Some("3"),
        Some("1C"),
        Some("DC"),
        Some("3C"),
        Some("1CL"),
        Some("3LC"),
        Some("DE"),
        Some("1E"),
        Some("3CE"),
    ];
    let cases: Vec<Case> =
        ctrls.iter().map(|&ctrl| file_case(&[IN_A], &file, ctrl, &rows, ctrl)).collect();
    check("file_one_input", &cases, &along_a(&ONE_INPUT_AT))
}

/// "Each sample point is separated by a newline and each column is separated by one or
/// more spaces or tabs. Comments begin with ‘#’ and continue to the end of that line.
/// They may appear anywhere in the file. Blank lines are ignored. The numbers shall be
/// real or integer.": what a file can look like for the same samples. "if the user
/// provides the data in random order the system will sort the data into isolines in each
/// dimension", and "If there are two or more data points with the same independent and
/// dependent values, then the duplicates shall be ignored".
pub fn text_of_a_file() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = hill_rows();
    let plain = lines(&rows);
    let each = |line: &dyn Fn(usize, f64, f64, f64) -> String| -> String {
        rows.iter().enumerate().map(|(k, row)| line(k, row[0], row[1], row[2])).collect()
    };
    // a number with a sign and an exponent, with digits that it does not need
    let long = |v: f64| if v < 0.0 { format!("{v:.20E}") } else { format!("+{v:.20E}") };
    // the ordinate of an isoline without a digit before or after the point, as C has it
    let short = |y: f64| match y {
        y if y == 0.0 => "0.",
        y if y == 0.5 => ".5",
        _ => "1.",
    };
    let mut shuffled = rows.clone();
    shuffled.reverse();
    shuffled.swap(2, 9);
    shuffled.swap(0, 5);
    let texts = [
        ("crlf", plain.replace('\n', "\r\n")),
        ("tabs", each(&|_, y, x, f| format!("\t {y:?}\t\t{x:?}  \t{f:?} \t\n"))),
        (
            "comments",
            format!(
                "# y x f(x,y)\n#\n\n{}#the end\n",
                each(&|k, y, x, f| match k % 3 {
                    0 => format!("#an isoline 1 2 3\n{y:?} {x:?} {f:?} # {k}\n"),
                    1 => format!("\n   \n{y:?} {x:?} {f:?}#no blank before it\n"),
                    _ => format!("{y:?} {x:?} {f:?}\n\t\n"),
                })
            ),
        ),
        ("no_newline", plain.trim_end().to_owned()),
        // the mark that some editors write at the start of a file of UTF-8
        ("byte_order_mark", format!("\u{feff}{plain}")),
        ("numbers", each(&|_, y, x, f| format!("{} {} {}\n", short(y), x as i32, long(f)))),
        ("zeros", each(&|_, y, x, f| format!("00{y:?} {x:e} {f:?}\n"))),
        ("random_order", lines(&shuffled)),
        ("twice", format!("{plain}{}", lines(&rows[3..8]))),
    ];
    let mut cases = Vec::new();
    for (name, text) in &texts {
        let file = write_file("text_of_a_file", name, text);
        cases.push(file_case(&[IN_B, IN_A], &file, Some("1,3"), &rows, Some("1,3")));
    }
    check("file_text", &cases, &two_input_points())
}

/// "A simple call to the $table_model function is illustrated using the two dimensional
/// sample set given in the above plots and tables. Let’s first assume this data is stored
/// in a file called sample.dat.": the file of 9.21.1 and the calls of 9.21.5
pub fn the_example_of_the_standard() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let text = "# 2-D table model sample example
#
# y  x  f(x,y)
#y=0 isoline
0.0 1.0  0.5
0.0 2.0  1.0
0.0 3.0  1.5
0.0 4.0  2.0
0.0 5.0  2.5
0.0 6.0  3.0
#y=0.5 isoline
0.5 1.0  1.0
0.5 3.0  2.0
0.5 5.0  3.0
#y=1.0 isoline
1.0 1.0  1.5
1.0 2.0  2.0
1.0 4.0  3.0
";
    // "The function being described is f(x,y)=0.5x + y"
    let rows = isolines_of_the_standard(|x, y| 0.5 * x + y);
    let file = write_file("standard", "sample", text);
    const ZERO: Input = ("0.0", |_, _, _| D::from(0.0));
    let cases = [
        // "I(a, b) <+ $table_model(0.0, V(a,b),"sample.dat");": "This instance specifies
        // zero for y and uses a module potential to interpolate x."
        file_case(&[ZERO, IN_A], &file, None, &rows, None),
        // "I(a, b) <+ $table_model(0.0, V(a,b),"sample.dat", "1LL,3LL");": "Linear
        // interpolation and extrapolation are specified in y and cubic interpolation with
        // linear extrapolation in x."
        file_case(&[ZERO, IN_A], &file, Some("1LL,3LL"), &rows, Some("1LL,3LL")),
        file_case(&[IN_B, IN_A], &file, None, &rows, None),
        file_case(&[IN_B, IN_A], &file, Some("1LL,3LL"), &rows, Some("1LL,3LL")),
    ];
    check("file_standard", &cases, &two_input_points())?;

    // the lookup pair of Figure 9-2, x = 3.5 and y = 0.25: linear interpolation has the
    // value of the function, which is linear
    let stmts = &cases[2].stmts;
    let desc = compile("file_standard", 9, false, &src("", stmts)).expect("compiles");
    let at = evaluate(desc, [3.5, 0.25, 0.0])?;
    assert_eq!((at.y, at.fatal), (0.5 * 3.5 + 0.25, false));
    Ok(())
}

/// "The file may contain multiple dependent variables, all sharing the same set of isoline
/// samples. A column in the data source may also be marked as ignore.": the columns of a
/// file that a call reads
pub fn columns() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // a number of the line, y, x and three functions of them
    let six: Vec<Vec<f64>> = hill_rows()
        .iter()
        .enumerate()
        .map(|(k, row)| {
            let (y, x) = (row[0], row[1]);
            vec![100.0 + k as f64, y, x, 0.5 * x + y, hill(x, y), x * y - 1.0]
        })
        .collect();
    let file = write_file("columns", "six", &lines(&six));
    let two = [IN_B, IN_A];
    let cases = [
        // "Ignore column 1, linear interpolation and constant extrapolation in all
        // dimensions, interpolation applies to dependent variable 3. There are at least 6
        // column in the data file."
        file_case(&two, &file, Some("I,1CC,1CC;3"), &select(&six, &[1, 2, 5]), Some("1CC,1CC")),
        file_case(&two, &file, Some("I,,3;2"), &select(&six, &[1, 2, 4]), Some(",3")),
        // "This is the default behavior when there are multiple dependent variables in
        // the file and there is no dependent variable selector specified in the control
        // string": the first one
        file_case(&two, &file, Some("I"), &select(&six, &[1, 2, 3]), None),
        file_case(&two, &file, Some("I,D,3C;1"), &select(&six, &[1, 2, 3]), Some("D,3C")),
    ];
    check("file_columns_two", &cases, &two_input_points())?;

    // x and three functions of it
    let four: Vec<Vec<f64>> = one_input_rows()
        .iter()
        .map(|row| vec![row[0], row[1], 2.0 * row[1] + 1.0, row[0] * row[0]])
        .collect();
    let file = write_file("columns", "four", &lines(&four));
    let one = [IN_A];
    let cases = [
        // "Column N+1 is taken as the dependent."
        file_case(&one, &file, None, &select(&four, &[0, 1]), None),
        file_case(&one, &file, Some(";2"), &select(&four, &[0, 2]), None),
        file_case(&one, &file, Some("3C;3"), &select(&four, &[0, 3]), Some("3C")),
        // a column that is ignored after the one of the input: the dependent variables
        // follow it
        file_case(&one, &file, Some("1,I"), &select(&four, &[0, 2]), Some("1")),
        file_case(&one, &file, Some("D,I;2"), &select(&four, &[0, 3]), Some("D")),
        // the third column as the input, which is not in its order in the file
        file_case(&one, &file, Some("I,I,3"), &select(&four, &[2, 3]), Some("3")),
    ];
    check("file_columns_one", &cases, &along_a(&ONE_INPUT_AT))?;

    // Calls of one module for the same file: the instances of a library share what a call
    // reads from a file, and what one call reads is not what another one reads if they
    // differ in a column or in how the input is looked up.
    let sum = |values: Vec<Value>| -> Value {
        Box::new(move |a, b, c| {
            let mut sum = D::from(0.0);
            let mut weight = 1.0;
            for value in &values {
                sum = sum + value(a, b, c)? * weight;
                weight *= 100.0;
            }
            Ok(sum)
        })
    };
    let other_columns = Case {
        decls: String::new(),
        stmts: format!(
            "y = $table_model(V(a), \"{file}\") + 100.0 * $table_model(V(a), \"{file}\", \";2\")
            + 10000.0 * $table_model(V(a), \"{file}\", \"I,I\");"
        ),
        value: sum(vec![
            expected(&one, &select(&four, &[0, 1]), None),
            expected(&one, &select(&four, &[0, 2]), None),
            expected(&one, &select(&four, &[2, 3]), None),
        ]),
    };
    let other_ends = Case {
        decls: String::new(),
        stmts: format!(
            "y = $table_model(V(a), \"{file}\", \"3\") + 100.0 * $table_model(V(a), \"{file}\", \"3C\")
            + 10000.0 * $table_model(V(a), \"{file}\", \"1\");"
        ),
        value: sum(vec![
            expected(&one, &select(&four, &[0, 1]), Some("3")),
            expected(&one, &select(&four, &[0, 1]), Some("3C")),
            expected(&one, &select(&four, &[0, 1]), Some("1")),
        ]),
    };
    // the same column of values, looked up in the same way, in two columns of inputs
    let other_inputs = Case {
        decls: String::new(),
        stmts: format!(
            "y = $table_model(V(a), \"{file}\", \"1,I,I\")
            + 100.0 * $table_model(V(a), \"{file}\", \"I,I,1\");"
        ),
        value: sum(vec![
            expected(&one, &select(&four, &[0, 3]), Some("1")),
            expected(&one, &select(&four, &[2, 3]), Some("1")),
        ]),
    };
    // the sum is of the size of 1e5: the tolerances are those of a value of that size
    let tol = Tol { floors: (1e3, 1e3), ..TOL };
    let found = differences(
        "file_columns_calls",
        &[other_columns, other_ends, other_inputs],
        &along_a(&ONE_INPUT_AT),
        tol,
    )?;
    assert!(found.is_empty(), "{}", found.join("\n"));

    // z, y, a number of the line, x and three functions
    let seven: Vec<Vec<f64>> = grid_rows()
        .iter()
        .enumerate()
        .map(|(k, row)| {
            let (z, y, x, f) = (row[0], row[1], row[2], row[3]);
            vec![z, y, k as f64, x, x + y + z, x * y * z, f]
        })
        .collect();
    let file = write_file("columns", "seven", &lines(&seven));
    let three = [IN_C, IN_B, IN_A];
    let cases = [
        // "Cubic spline interpolation in dimension 3, (column 1), closest lookup in
        // dimension 2 (column 2), ignore column 3, and use linear interpolation on the
        // innermost dimension (dimension 1, column 4). Interpolate dependent variable 3
        // (column 7). This file has at least 7 columns."
        file_case(&three, &file, Some("3,D,I,1;3"), &select(&seven, &[0, 1, 3, 6]), Some("3,D,1")),
        file_case(&three, &file, Some("1,1,I;2"), &select(&seven, &[0, 1, 3, 5]), Some("1,1")),
    ];
    check("file_columns_three", &cases, &three_input_points())
}

/// "Cubic spline interpolation generates a spline for each isoline being interpolated.":
/// a spline through isolines needs room for each of them, which is not in the instance
/// for a file
pub fn splines_through_isolines() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = hill_rows();
    let file = write_file("splines", "two", &lines(&rows));
    let ctrls = ["3,3", "3,1", "3,D", "3C,3", "3CL,3LC", "3E,1C", "D,3", "1,3E"];
    let cases: Vec<Case> = ctrls
        .iter()
        .map(|&ctrl| file_case(&[IN_B, IN_A], &file, Some(ctrl), &rows, Some(ctrl)))
        .collect();
    check("file_splines_two", &cases, &two_input_points())?;

    let rows = grid_rows();
    let file = write_file("splines", "three", &lines(&rows));
    let ctrls = ["3,3,3", "3,1,3", "1,3,1", "D,3,3", "3C,3,D", "3,3C,1E"];
    let cases: Vec<Case> = ctrls
        .iter()
        .map(|&ctrl| file_case(&[IN_C, IN_B, IN_A], &file, Some(ctrl), &rows, Some(ctrl)))
        .collect();
    check("file_splines_three", &cases, &three_input_points())
}

/// The quadratic spline of the samples of a file: the spline of an isoline of samples,
/// which the module computes once for the instances that share the samples, and the
/// spline through isolines
pub fn quadratic() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let file = write_file("quadratic", "one", &lines(&rows));
    let cases: Vec<Case> = ["2", "2C", "2CL", "2LC", "2E"]
        .iter()
        .map(|&ctrl| file_case(&[IN_A], &file, Some(ctrl), &rows, Some(ctrl)))
        .collect();
    check("file_quadratic_one", &cases, &along_a(&ONE_INPUT_AT))?;

    let rows = hill_rows();
    let file = write_file("quadratic", "two", &lines(&rows));
    let ctrls = ["2,2", "2,3", "3,2", "2,1", "1,2", "2C,D", "D,2LC", "2E,2C"];
    let cases: Vec<Case> = ctrls
        .iter()
        .map(|&ctrl| file_case(&[IN_B, IN_A], &file, Some(ctrl), &rows, Some(ctrl)))
        .collect();
    check("file_quadratic_two", &cases, &two_input_points())?;

    let rows = grid_rows();
    let file = write_file("quadratic", "three", &lines(&rows));
    let ctrls = ["2,2,2", "2,3,1", "3,2,2", "1,2,D", "2C,1,2"];
    let cases: Vec<Case> = ctrls
        .iter()
        .map(|&ctrl| file_case(&[IN_C, IN_B, IN_A], &file, Some(ctrl), &rows, Some(ctrl)))
        .collect();
    check("file_quadratic_three", &cases, &three_input_points())
}

/// "file_name ::= string_literal | string_parameter": the name of the file as a parameter
/// and as a local parameter. A simulator that changes a parameter sets the model and its
/// instances up again; the instance then reads the file of the new name.
pub fn name_from_a_parameter() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows_a = one_input_rows();
    let rows_b: Vec<Vec<f64>> = rows_a.iter().map(|row| vec![row[0], 2.0 * row[1] + 1.0]).collect();
    let file_a = write_file("parameter", "a", &lines(&rows_a));
    let file_b = write_file("parameter", "b", &lines(&rows_b));
    let (name_a, name_b) = (c_name(&file_a), c_name(&file_b));
    let decls =
        format!("parameter string f = \"{file_a}\";\n    localparam string g = \"{file_b}\";");
    let stmts = "y = $table_model(V(a), f, \"3C\") + 10.0 * $table_model(V(a), g);";
    let of_a = expected(&[IN_A], &rows_a, Some("3C"));
    let of_b = expected(&[IN_A], &rows_b, Some("3C"));
    let of_g = expected(&[IN_A], &rows_b, None);
    for compact in [true, false] {
        let desc = compile("file_parameter", 0, compact, &src(&decls, stmts)).expect("compiles");
        let f = desc.param_id("f");
        let mut differences = Vec::new();
        // what an instance has at every input, held against the samples `of_f` of the file
        // that the parameter names
        type Sim = crate::mock_sim::MockSimulation;
        let mut held = |what: &str,
                        model: &OsdiModel,
                        instance: &OsdiInstance,
                        sim: &mut Sim,
                        of_f: &Value|
         -> Result<()> {
            for a in ONE_INPUT_AT {
                let at = evaluate_again(desc, model, instance, sim, [a, 0.5, -0.25], false)?;
                let (a, b, c) = (D::var(a, A), D::var(0.5, B), D::var(-0.25, C));
                let exp = of_f(a, b, c).unwrap() + of_g(a, b, c).unwrap() * 10.0;
                let what = format!("compact={compact} {what} at {}", a.v);
                differences.extend(compare(&what, &at, Ok(exp), TOL));
            }
            Ok(())
        };
        // the default of the parameter
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        held("the default", &model, &instance, &mut sim, &of_a)?;
        // a model with another file
        let other = desc.new_model();
        other.set_str_param(f, name_b);
        other.process_params()?;
        let mut other_instance = other.new_instance();
        let mut other_sim = other_instance.mock_simulation(&other, desc.num_terminals, T)?;
        held("another file", &other, &other_instance, &mut other_sim, &of_b)?;
        held("the default again", &model, &instance, &mut sim, &of_a)?;
        // the parameter changes: a set-up that keeps what the instance keeps follows
        other.set_str_param(f, name_a);
        other.process_params()?;
        other_instance.setup_again(&other, desc.num_terminals, T, false)?;
        held("a changed name", &other, &other_instance, &mut other_sim, &of_a)?;
        other.set_str_param(f, name_b);
        other.process_params()?;
        other_instance.setup_again(&other, desc.num_terminals, T, false)?;
        held("the name of before", &other, &other_instance, &mut other_sim, &of_b)?;
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }
    Ok(())
}

/// "The state of the data source is captured on the first call to the table model
/// function. Any change after this point is ignored.": an instance has what the file had
/// at its first call, whatever becomes of the file, until the simulator starts it afresh
pub fn captured_once() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    type Sim = crate::mock_sim::MockSimulation;
    for compact in [true, false] {
        let name = file_name("captured_once", &format!("samples_{compact}"));
        let stmts = format!("y = $table_model(V(a), \"{name}\");");
        std::fs::write(&name, "0 0\n1 1\n2 4\n").unwrap();
        let desc = compile("file_captured_once", 0, compact, &src("", &stmts)).expect("compiles");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        // y, its derivative by the potential of a, and whether the evaluation ended well
        let y = |instance: &OsdiInstance, sim: &mut Sim, a: f64| -> Result<_> {
            let at = evaluate_again(desc, &model, instance, sim, [a, 0.0, 0.0], false)?;
            Ok(([at.y, at.jacobian[0][A]], !at.fatal))
        };
        assert_eq!(y(&instance, &mut sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
        // the file has other samples, in as many bytes
        std::fs::write(&name, "0 0\n1 3\n2 4\n").unwrap();
        assert_eq!(y(&instance, &mut sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 1.5)?, ([2.5, 3.0], true), "compact={compact}");
        // another instance has what the file has at its own first call
        let mut other = model.new_instance();
        let mut other_sim = other.mock_simulation(&model, desc.num_terminals, T)?;
        assert_eq!(y(&other, &mut other_sim, 0.5)?, ([1.5, 3.0], true), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
        // a set-up that keeps what the instance keeps between two evaluations, as one for
        // another temperature does
        instance.setup_again(&model, desc.num_terminals, T + 25.0, false)?;
        assert_eq!(y(&instance, &mut sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
        // the file is gone: both instances have what they read
        std::fs::remove_file(&name).unwrap();
        assert_eq!(y(&instance, &mut sim, 1.5)?, ([2.5, 3.0], true), "compact={compact}");
        assert_eq!(y(&other, &mut other_sim, 1.5)?, ([3.5, 1.0], true), "compact={compact}");
        // an instance that starts now has no file
        let mut third = model.new_instance();
        let mut third_sim = third.mock_simulation(&model, desc.num_terminals, T)?;
        let no_file = |instance: &OsdiInstance, sim: &mut Sim| -> Result<bool> {
            let at = evaluate_again(desc, &model, instance, sim, [0.5, 0.0, 0.0], false)?;
            Ok(at.fatal
                && at.y == 0.0
                && at.said.len() == 1
                && at.said[0].contains("$table_model")
                && at.said[0].contains(&name)
                && at.said[0].contains("cannot be opened"))
        };
        assert!(no_file(&third, &mut third_sim)?, "compact={compact}");
        // the file is there again: a set-up that starts the first instance afresh makes
        // its next call a first call
        std::fs::write(&name, "0 0\n1 5\n2 4\n").unwrap();
        assert_eq!(y(&instance, &mut sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
        instance.setup_again(&model, desc.num_terminals, T, true)?;
        assert_eq!(y(&instance, &mut sim, 0.5)?, ([2.5, 5.0], true), "compact={compact}");
        assert_eq!(y(&other, &mut other_sim, 0.5)?, ([1.5, 3.0], true), "compact={compact}");
        // the instance without a file stays without one, as samples that are no table do,
        // until it starts afresh
        assert!(no_file(&third, &mut third_sim)?, "compact={compact}");
        third.setup_again(&model, desc.num_terminals, T + 25.0, false)?;
        assert!(no_file(&third, &mut third_sim)?, "compact={compact}");
        third.setup_again(&model, desc.num_terminals, T, true)?;
        assert_eq!(y(&third, &mut third_sim, 0.5)?, ([2.5, 5.0], true), "compact={compact}");
        // a file that is what the instance read but for its last number
        std::fs::write(&name, "0 0\n1 5\n2 6\n").unwrap();
        third.setup_again(&model, desc.num_terminals, T, true)?;
        assert_eq!(y(&third, &mut third_sim, 1.5)?, ([5.5, 1.0], true), "compact={compact}");
        assert_eq!(y(&instance, &mut sim, 1.5)?, ([4.5, -1.0], true), "compact={compact}");
        // Two files that differ in the eighth and in the sixteenth byte. The module knows a
        // file by a hash of its bytes, eight of them at a time: these two are the same for
        // one that multiplies and does not bring the upper half of a product down.
        for (text, at_zero, at_one) in [
            ("0 0.0004\n1 1.0042\n2 4.0\n", 0.0004, 1.0042),
            ("0 0.0008\n1 1.0082\n2 4.0\n", 0.0008, 1.0082),
        ] {
            std::fs::write(&name, text).unwrap();
            third.setup_again(&model, desc.num_terminals, T, true)?;
            let ([value, slope], ok) = y(&third, &mut third_sim, 0.5)?;
            assert!(
                ok && close(value, 0.5 * (at_zero + at_one), 1e-12, 1.0)
                    && close(slope, at_one - at_zero, 1e-12, 1.0),
                "compact={compact}, {text:?}: {value} with the slope {slope}"
            );
        }
    }
    Ok(())
}

/// The instances that a simulator sets up one after the other, before one of them looks a
/// value up, read the file once: what the first of them reads is the file for all of
/// them, whatever becomes of the file meanwhile. An instance that is set up after that
/// reads the file as it is then.
pub fn read_once_for_a_setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    type Sim = crate::mock_sim::MockSimulation;
    for compact in [true, false] {
        let name = file_name("read_once", &format!("samples_{compact}"));
        let stmts = format!("y = $table_model(V(a), \"{name}\");");
        std::fs::write(&name, "0 0\n1 1\n2 4\n").unwrap();
        let desc = compile("file_read_once", 0, compact, &src("", &stmts)).expect("compiles");
        let model = desc.new_model();
        model.process_params()?;
        // y, its derivative by the potential of a, and whether the evaluation ended well
        let y = |instance: &OsdiInstance, sim: &mut Sim, a: f64| -> Result<_> {
            let at = evaluate_again(desc, &model, instance, sim, [a, 0.0, 0.0], false)?;
            Ok(([at.y, at.jacobian[0][A]], !at.fatal))
        };
        // three instances are set up, and then the first one looks a value up
        let mut first = model.new_instance();
        let mut first_sim = first.mock_simulation(&model, desc.num_terminals, T)?;
        let mut second = model.new_instance();
        let mut second_sim = second.mock_simulation(&model, desc.num_terminals, T)?;
        let mut third = model.new_instance();
        let mut third_sim = third.mock_simulation(&model, desc.num_terminals, T)?;
        assert_eq!(y(&first, &mut first_sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
        // the file has other samples: the second instance has what the first one read
        std::fs::write(&name, "0 0\n1 3\n2 4\n").unwrap();
        assert_eq!(y(&second, &mut second_sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
        // and so has the third one, when the file is gone
        std::fs::remove_file(&name).unwrap();
        assert_eq!(y(&third, &mut third_sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
        // an instance that is set up now reads the file as it is now: there is none
        let mut late = model.new_instance();
        let mut late_sim = late.mock_simulation(&model, desc.num_terminals, T)?;
        let at = evaluate_again(desc, &model, &late, &mut late_sim, [0.5, 0.0, 0.0], false)?;
        assert!(
            at.fatal && at.said.len() == 1 && at.said[0].contains("cannot be opened"),
            "compact={compact}: {:?}",
            at.said
        );

        // The file is there with the other samples, and two instances start afresh: the
        // first one reads it, and the second one has what the first one read
        std::fs::write(&name, "0 0\n1 3\n2 4\n").unwrap();
        first.setup_again(&model, desc.num_terminals, T, true)?;
        second.setup_again(&model, desc.num_terminals, T, true)?;
        assert_eq!(y(&first, &mut first_sim, 0.5)?, ([1.5, 3.0], true), "compact={compact}");
        std::fs::remove_file(&name).unwrap();
        assert_eq!(y(&second, &mut second_sim, 0.5)?, ([1.5, 3.0], true), "compact={compact}");
        // the third one was not set up again and keeps what it has
        assert_eq!(y(&third, &mut third_sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");

        // The same once more with the file as it was: what the first instance reads is
        // what the module has already, and the second one has it without the file
        std::fs::write(&name, "0 0\n1 3\n2 4\n").unwrap();
        first.setup_again(&model, desc.num_terminals, T, true)?;
        second.setup_again(&model, desc.num_terminals, T, true)?;
        assert_eq!(y(&first, &mut first_sim, 0.5)?, ([1.5, 3.0], true), "compact={compact}");
        std::fs::remove_file(&name).unwrap();
        assert_eq!(y(&second, &mut second_sim, 0.5)?, ([1.5, 3.0], true), "compact={compact}");

        // A set-up of an instance after the file was read: an instance that starts
        // afresh and was set up before it reads the file as it is now
        std::fs::write(&name, "0 0\n1 5\n2 4\n").unwrap();
        first.setup_again(&model, desc.num_terminals, T, true)?;
        second.setup_again(&model, desc.num_terminals, T, true)?;
        assert_eq!(y(&first, &mut first_sim, 0.5)?, ([2.5, 5.0], true), "compact={compact}");
        std::fs::write(&name, "0 0\n1 7\n2 4\n").unwrap();
        third.setup_again(&model, desc.num_terminals, T + 25.0, false)?;
        assert_eq!(y(&second, &mut second_sim, 0.5)?, ([3.5, 7.0], true), "compact={compact}");
        assert_eq!(y(&third, &mut third_sim, 0.5)?, ([0.5, 1.0], true), "compact={compact}");
    }
    Ok(())
}

/// A file that is no table: the first call of an instance ends with a fatal error that
/// names the file and says what is wrong with it, and so does every later one
pub fn bad_files() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let digits = format!("0 {}\n1 2\n", "1".repeat(70));
    // (the call, a name, the text of the file or none for a file that is not there, parts
    // of what the module says)
    let one = "y = $table_model(V(a), f);";
    let second = "y = $table_model(V(a), f, \";2\");";
    let two = "y = $table_model(V(b), V(a), f);";
    let cases: Vec<(&str, &str, Option<&str>, Vec<&str>)> = vec![
        (one, "missing", None, vec!["cannot be opened"]),
        (one, "empty", Some(""), vec!["no samples"]),
        (one, "comments", Some("# nothing\n\n   \n#\n"), vec!["no samples"]),
        // "The numbers shall be real or integer."
        (one, "word", Some("0 1\n1 x\n2 4\n"), vec!["line 2", "'x' is no number"]),
        (one, "unit", Some("0 1\n\n# a comment\n1 2.0V\n"), vec!["line 4", "'2.0V' is no"]),
        (one, "scale_factor", Some("0 1\n1 1.5m\n"), vec!["line 2", "'1.5m' is no number"]),
        (one, "hexadecimal", Some("0x10 1\n1 2\n"), vec!["line 1", "'0x10' is no number"]),
        (one, "nan", Some("0 nan\n1 2\n"), vec!["line 1", "'nan' is no number"]),
        (one, "infinity", Some("0 1\n1 -inf\n"), vec!["line 2", "'-inf' is no number"]),
        (one, "exponent", Some("0 1e\n1 2\n"), vec!["line 1", "'1e' is no number"]),
        (one, "exponent_sign", Some("0 1e+\n1 2\n"), vec!["line 1", "'1e+' is no number"]),
        (one, "two_signs", Some("0 --1\n1 2\n"), vec!["line 1", "'--1' is no number"]),
        (one, "comma", Some("0 1,5\n1 2\n"), vec!["line 1", "'1,5' is no number"]),
        (one, "fortran", Some("0 1d3\n1 2\n"), vec!["line 1", "'1d3' is no number"]),
        (one, "point", Some("0 .\n1 2\n"), vec!["line 1", "'.' is no number"]),
        (one, "sign", Some("0 +\n1 2\n"), vec!["line 1", "'+' is no number"]),
        (one, "underscore", Some("0 1_000\n1 2\n"), vec!["line 1", "'1_000' is no number"]),
        (one, "seventy_digits", Some(&digits), vec!["line 1", "is no number"]),
        // "thus keeping the input data as a set of data rows all with the same number of
        // points"
        (one, "more", Some("0 1\n1 2 3\n2 4\n"), vec!["line 2 has 3 columns", "have 2"]),
        (one, "less", Some("0 1 5\n1 2 5\n\n2\n"), vec!["line 4 has 1 column ", "have 3"]),
        // a column that the file does not have
        (second, "two_columns", Some("0 1\n1 2\n"), vec!["line 1 has 2 columns", "column 3"]),
        (one, "one_column", Some("# x\n0\n1\n"), vec!["line 2 has 1 column ", "column 2"]),
        (two, "no_value", Some("0 0\n0 1\n1 0\n1 1\n"), vec!["has 2 columns", "column 3"]),
        // "The minimum data requirement is to have the product of at least two points per
        // dimension"
        (one, "one_sample", Some("0 1\n"), vec!["less than two samples"]),
        // a file with the same bytes and another name: the module names the one of the call
        (one, "one_sample_again", Some("0 1\n"), vec!["less than two samples"]),
        (one, "one_sample_twice", Some("0 1\n0 1\n"), vec!["less than two samples"]),
        (two, "one_isoline", Some("0 0 1\n0 1 2\n0 2 3\n"), vec!["less than two samples"]),
        (two, "short_isoline", Some("0 0 1\n0 1 2\n1 0 3\n"), vec!["less than two samples"]),
        // "If there are two or more data points with the same independent values but
        // different dependent values then an error is generated."
        (one, "two_values", Some("0 1\n1 2\n1 2.5\n2 3\n"), vec!["same inputs"]),
        // a number that a double does not hold
        (one, "too_large", Some("0 1\n1 1e999\n"), vec!["not a finite number"]),
    ];
    let decls = "parameter string f = \"\";";
    for compact in [true, false] {
        // the module of the first call (`one`), for what follows the loop
        let mut of_one = None;
        for (k, call) in [one, second, two].into_iter().enumerate() {
            let desc = compile("file_bad", k, compact, &src(decls, call)).expect("compiles");
            if k == 0 {
                of_one = Some(desc);
            }
            for &(of, name, text, ref parts) in &cases {
                if of != call {
                    continue;
                }
                let file = file_name("bad", name);
                match text {
                    Some(text) => std::fs::write(&file, text).unwrap(),
                    None => {
                        let _ = std::fs::remove_file(&file);
                    }
                }
                let model = desc.new_model();
                model.set_str_param(desc.param_id("f"), c_name(&file));
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
                // twice: the second call says what the first one said
                for nth in 0..2 {
                    let v = [0.5 + nth as f64, 0.5, 0.0];
                    let at = evaluate_again(desc, &model, &instance, &mut sim, v, false)?;
                    let said = at.said.first().map_or("", String::as_str);
                    assert!(
                        at.fatal
                            && at.y == 0.0
                            && at.said.len() == 1
                            && said.contains("$table_model")
                            && said.contains(&file)
                            && parts.iter().all(|part| said.contains(part)),
                        "compact={compact} {name}, call {nth}: fatal {}, y {}, said {:?}, \
                         expected a fatal error with {parts:?}",
                        at.fatal,
                        at.y,
                        at.said
                    );
                }
            }
        }

        // A file that is no table and then is one: the instance that read it stays
        // without a table, one that starts later has it.
        let desc = of_one.expect("compiles");
        let file = write_file("bad", &format!("mended_{compact}"), "0 1\n1 x\n2 4\n");
        let model = desc.new_model();
        model.set_str_param(desc.param_id("f"), c_name(&file));
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, T)?;
        let first = evaluate_again(desc, &model, &instance, &mut sim, [0.5, 0.0, 0.0], false)?;
        assert!(first.fatal && first.said.len() == 1, "compact={compact}: {:?}", first.said);
        std::fs::write(&file, "0 1\n1 2\n2 4\n").unwrap();
        let again = evaluate_again(desc, &model, &instance, &mut sim, [0.5, 0.0, 0.0], false)?;
        assert!(again.fatal && again.said == first.said, "compact={compact}: {:?}", again.said);
        let mut other = model.new_instance();
        let mut other_sim = other.mock_simulation(&model, desc.num_terminals, T)?;
        let at = evaluate_again(desc, &model, &other, &mut other_sim, [0.5, 0.0, 0.0], false)?;
        assert_eq!((at.y, at.fatal, at.said.len()), (1.5, false, 0), "compact={compact}");
    }
    Ok(())
}

/// A look-up whose inputs are parameters is one of the set-up of the instance: the set-up
/// reads the file, in a part of the library that is not the one of the evaluation
pub fn look_ups_of_the_setup() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let file = write_file("setup", "samples", &lines(&rows));
    const P: Input = ("p", |_, _, _| D::from(1.75));
    const P_MORE: Input = ("(p + 3.0)", |_, _, _| D::from(4.75));
    let (of_p, of_a, of_more) = (
        expected(&[P], &rows, Some("3")),
        expected(&[IN_A], &rows, Some("3")),
        expected(&[P_MORE], &rows, Some("1C")),
    );
    let case = Case {
        decls: "parameter real p = 1.75;".to_owned(),
        stmts: format!(
            "y = $table_model(p, \"{file}\", \"3\") + $table_model(V(a), \"{file}\", \"3\")
            + $table_model(p + 3.0, \"{file}\", \"1C\");"
        ),
        value: Box::new(move |a, b, c| Ok(of_p(a, b, c)? + of_a(a, b, c)? + of_more(a, b, c)?)),
    };
    check("file_setup", &[case], &along_a(&ONE_INPUT_AT))
}

/// A descriptor that threads may use at the same time
struct Shared(&'static OsdiDescriptor);
// SAFETY: a descriptor is not written to
unsafe impl Sync for Shared {}

impl Shared {
    fn desc(&self) -> &'static OsdiDescriptor {
        self.0
    }
}

/// Threads may evaluate instances at the same time, and the instances of a library share
/// what the module reads from a file: instances that start at the same time, for a file
/// that none has read, have the samples of the file each.
pub fn instances_at_once() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const THREADS: usize = 8;
    const ROUNDS: usize = 12;
    let base = one_input_rows();
    let decls = "parameter string f = \"\";";
    let stmts = "y = $table_model(V(a), f, \"3\");";
    for compact in [true, false] {
        let desc = compile("file_at_once", 0, compact, &src(decls, stmts)).expect("compiles");
        let shared = Shared(desc);
        for round in 0..ROUNDS {
            let rows: Vec<Vec<f64>> =
                base.iter().map(|row| vec![row[0], row[1] + round as f64]).collect();
            let file = write_file("at_once", &format!("{compact}_{round}"), &lines(&rows));
            let name = c_name(&file);
            let barrier = std::sync::Barrier::new(THREADS);
            // (y, its derivative by the potential of a, a fatal error) for each input
            let got: Vec<Vec<(f64, f64, bool)>> = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..THREADS)
                    .map(|_| {
                        scope.spawn(|| {
                            let desc = shared.desc();
                            let model = desc.new_model();
                            model.set_str_param(desc.param_id("f"), name);
                            model.process_params().unwrap();
                            let mut instance = model.new_instance();
                            let mut sim =
                                instance.mock_simulation(&model, desc.num_terminals, T).unwrap();
                            barrier.wait();
                            ONE_INPUT_AT
                                .iter()
                                .map(|&a| {
                                    sim.set_voltage("a", a);
                                    sim.clear();
                                    let flags = EvalFlags::ANALYSIS_DC | EvalFlags::CALC_OP;
                                    let ret = instance.eval(&model, &mut sim, flags);
                                    instance.load_dae(&model, &mut sim);
                                    (
                                        instance.real_opvar(&model, desc.opvar_id("y")),
                                        sim.read_jacobian_entry("b", "a").map_or(0.0, |e| e.0),
                                        ret.contains(EvalRetFlags::EVAL_RET_FLAG_FATAL),
                                    )
                                })
                                .collect()
                        })
                    })
                    .collect();
                threads.into_iter().map(|thread| thread.join().unwrap()).collect()
            });
            let value = expected(&[IN_A], &rows, Some("3"));
            for (thread, got) in got.iter().enumerate() {
                for (a, &(y, dy, fatal)) in zip(ONE_INPUT_AT, got) {
                    let exp = value(D::var(a, A), D::var(0.0, B), D::var(0.0, C)).unwrap();
                    assert!(
                        !fatal
                            && close(y, exp.v, TOL.rel.0, TOL.floors.0)
                            && close(dy, exp.d[A], TOL.rel.1, TOL.floors.1),
                        "compact={compact}, round {round}, thread {thread}, at {a}: y {y}, its \
                         derivative {dy}, fatal {fatal}; expected {} and {}",
                        exp.v,
                        exp.d[A]
                    );
                }
            }
        }
    }
    Ok(())
}

/// A file of many samples, and one whose isolines are many
pub fn sizes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let grid = |isolines: usize, samples: usize| -> Vec<Vec<f64>> {
        let mut rows = Vec::new();
        for i in 0..isolines {
            let y = -1.0 + 3.0 * i as f64 / isolines as f64;
            for j in 0..samples {
                let x = 7.0 * j as f64 / samples as f64;
                rows.push(vec![y, x, hill(x, y)]);
            }
        }
        rows
    };
    let points =
        [[0.0, 0.0, 0.0], [3.1, 0.7, 0.0], [6.9, -0.99, 0.0], [8.0, 2.5, 0.0], [-1.0, 1.0, 0.0]];
    // 150 isolines of 400 samples
    let large = grid(150, 400);
    let file = write_file("sizes", "large", &lines(&large));
    let two = [IN_B, IN_A];
    let cases = [
        file_case(&two, &file, Some("1,3"), &large, Some("1,3")),
        file_case(&two, &file, Some("D,1C"), &large, Some("D,1C")),
    ];
    check("file_sizes_large", &cases, &points)?;
    // a spline through 60 isolines
    let medium = grid(60, 40);
    let file = write_file("sizes", "medium", &lines(&medium));
    let cases = [
        file_case(&two, &file, Some("3,3"), &medium, Some("3,3")),
        file_case(&two, &file, Some("3C,1"), &medium, Some("3C,1")),
    ];
    check("file_sizes_medium", &cases, &points)
}
