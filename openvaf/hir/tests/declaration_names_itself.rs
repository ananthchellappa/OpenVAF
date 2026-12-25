//! A declaration that names itself is an error of the source, with an error that says so:
//! an alias whose chain of aliases comes back to it, a parameter whose value or range
//! reads the parameter, and a discipline whose binding names a slot of a discipline.
//!
//! Such a declaration asks for its own answer: the type of a parameter without a declared
//! type is the type of its value, and the natures of a discipline are those that its
//! bindings name. A ring of these questions has the error type for its answer, and a
//! binding to a slot is not looked up.

use hir::CompilationDB;

/// The errors of `text`, in the order of the text: the line and the column where each is
/// marked, and its message
fn errors(text: &str) -> Vec<(u32, u32, String)> {
    let db = CompilationDB::new_virtual(text).unwrap();
    let diagnostics = db.compilation_unit().test_diagnostics(&db);
    let mut errors = Vec::new();
    let mut lines = diagnostics.lines();
    while let Some(line) = lines.next() {
        let Some(message) = line.strip_prefix("error: ") else { continue };
        //   --> /root.va:<line>:<column>
        let place = lines.next().and_then(|line| line.split_once("--> /root.va:"));
        let (line, column) = place
            .and_then(|(_, place)| place.split_once(':'))
            .unwrap_or_else(|| panic!("the error '{message}' has no place:\n{diagnostics}"));
        errors.push((line.parse().unwrap(), column.parse().unwrap(), message.to_owned()));
    }
    errors.sort();
    errors
}

/// The errors of a module with the declarations `items`, which begin in line 2
fn module(items: &str) -> Vec<(u32, u32, String)> {
    errors(&format!("module m;\n{items}\nendmodule\n"))
}

fn itself(line: u32, column: u32, name: &str) -> (u32, u32, String) {
    (line, column, format!("definition of '{name}' references '{name}' itself"))
}

fn own_alias(line: u32, column: u32, name: &str, alias: &str) -> (u32, u32, String) {
    (line, column, format!("definition of '{name}' references its own alias '{alias}'"))
}

fn afterwards(line: u32, column: u32, def: &str, param: &str) -> (u32, u32, String) {
    let message =
        format!("definition of '{def}' references parameter '{param}' defined afterwards");
    (line, column, message)
}

fn alias_cycle(line: u32, alias: &str) -> (u32, u32, String) {
    (line, 1, format!("alias chain of '{alias}' forms a cycle"))
}

fn nature_identifier(line: u32, column: u32) -> (u32, u32, String) {
    (line, column, "illegal nature identifier".to_owned())
}

const VOLTAGE: &str = "nature Voltage; units = \"V\"; access = V; abstol = 1e-6; endnature\n";

/// No error
const NONE: [(u32, u32, String); 0] = [];

// A parameter without a declared type: its type is that of its value

#[test]
fn parameter_untyped_is_its_own_value() {
    assert_eq!(module("parameter q = q;"), [itself(2, 15, "q")]);
}

#[test]
fn local_parameter_untyped_is_its_own_value() {
    assert_eq!(module("localparam q = q;"), [itself(2, 16, "q")]);
}

#[test]
fn parameter_untyped_in_its_own_value() {
    assert_eq!(module("parameter q = q + 1.0;"), [itself(2, 15, "q")]);
}

#[test]
fn parameter_untyped_in_its_own_range() {
    assert_eq!(module("parameter q = 1 from [0:q];"), [itself(2, 25, "q")]);
}

#[test]
fn parameter_untyped_excludes_itself() {
    assert_eq!(module("parameter q = 1.0 exclude q;"), [itself(2, 27, "q")]);
}

#[test]
fn parameter_untyped_given_itself() {
    assert_eq!(module("parameter q = $param_given(q) ? 1 : 0;"), [itself(2, 28, "q")]);
}

#[test]
fn parameter_untyped_argument_of_a_function_in_its_own_value() {
    let function = "analog function real f; input x; real x; f = x; endfunction";
    assert_eq!(module(&format!("{function}\nparameter q = f(q);")), [itself(3, 17, "q")]);
}

/// The parameter is read by the analog block too: one error, that of the declaration
#[test]
fn parameter_untyped_is_its_own_value_and_is_used() {
    let text = "`include \"disciplines.vams\"\nmodule m(a, b);\ninout a, b;\nelectrical a, b;\n\
                parameter q = q;\nanalog I(a, b) <+ q * V(a, b);\nendmodule\n";
    assert_eq!(errors(text), [itself(5, 15, "q")]);
}

/// The value is an alias of the parameter: the parameter itself, and the error names the
/// alias, which is what the mark is on
#[test]
fn parameter_untyped_is_its_own_alias() {
    assert_eq!(module("parameter p = a;\naliasparam a = p;"), [own_alias(2, 15, "p", "a")]);
}

/// An alias of the alias, the alias in the range, and the alias by its path
#[test]
fn parameter_untyped_reads_its_own_alias() {
    assert_eq!(
        module("parameter p = a2;\naliasparam a1 = p;\naliasparam a2 = a1;"),
        [own_alias(2, 15, "p", "a2")]
    );
    assert_eq!(
        module("parameter p = 1.0 from [0:al];\naliasparam al = p;"),
        [own_alias(2, 27, "p", "al")]
    );
    assert_eq!(module("parameter p = m.al;\naliasparam al = p;"), [own_alias(2, 15, "p", "al")]);
}

/// By its path in the module: in the value, in the range and with `$param_given`
#[test]
fn parameter_untyped_is_its_own_value_by_a_path() {
    assert_eq!(module("parameter q = m.q;"), [itself(2, 15, "q")]);
    assert_eq!(module("parameter q = 1 from [0:m.q];"), [itself(2, 25, "q")]);
    assert_eq!(module("parameter q = $param_given(m.q) ? 1 : 0;"), [itself(2, 28, "q")]);
}

/// An element of an array without a type, which is an error of its own
#[test]
fn element_of_an_array_parameter_untyped_is_its_own_value() {
    assert_eq!(
        module("parameter arr[0:1] = {arr[0], 1.0};"),
        [
            (2, 11, "an array parameter is declared without a type".to_owned()),
            itself(2, 23, "arr[0]")
        ]
    );
}

// Parameters without a declared type in a ring: one of two is declared after the other,
// which is the error that parameters with a type have

#[test]
fn parameters_untyped_ring_of_two() {
    assert_eq!(module("parameter p = q;\nparameter q = p;"), [afterwards(2, 15, "p", "q")]);
}

#[test]
fn parameters_untyped_ring_through_a_local_parameter() {
    assert_eq!(module("parameter p = lp;\nlocalparam lp = p;"), [afterwards(2, 15, "p", "lp")]);
}

#[test]
fn parameters_untyped_ring_of_two_ranges() {
    assert_eq!(
        module("parameter p = 1 from [0:q];\nparameter q = 2 from [0:p];"),
        [afterwards(2, 25, "p", "q")]
    );
}

#[test]
fn parameters_untyped_ring_of_three() {
    assert_eq!(
        module("parameter p = q + 1;\nparameter q = r * 2;\nparameter r = p;"),
        [afterwards(2, 15, "p", "q"), afterwards(3, 15, "q", "r")]
    );
}

// A parameter with a declared type that reads itself: "[...] constant numbers and
// previously defined parameters." (Verilog-AMS 2023, 3.4)

#[test]
fn parameter_real_is_its_own_value() {
    assert_eq!(module("parameter real q = q;"), [itself(2, 20, "q")]);
}

#[test]
fn parameter_integer_is_its_own_value() {
    assert_eq!(module("parameter integer q = q;"), [itself(2, 23, "q")]);
}

#[test]
fn local_parameter_real_is_its_own_value() {
    assert_eq!(module("localparam real q = q;"), [itself(2, 21, "q")]);
}

#[test]
fn parameter_real_in_its_own_range() {
    assert_eq!(module("parameter real q = 1.0 from [0:q];"), [itself(2, 32, "q")]);
}

#[test]
fn parameter_real_excludes_itself() {
    assert_eq!(module("parameter real q = 1.0 exclude q;"), [itself(2, 32, "q")]);
}

#[test]
fn parameter_real_given_itself() {
    assert_eq!(module("parameter real q = $param_given(q) ? 1.0 : 0.0;"), [itself(2, 33, "q")]);
}

#[test]
fn parameter_real_argument_of_a_function_in_its_own_value() {
    let function = "analog function real f; input x; real x; f = x; endfunction";
    assert_eq!(module(&format!("{function}\nparameter real q = f(q);")), [itself(3, 22, "q")]);
}

// A parameter with a declared type that reads itself by a name that is no plain name: a
// path that leads to the parameter is a name of it, however it is written

/// The value is the parameter by its path in the module: alone, in an expression, as the
/// argument of a function, and from `$root`
#[test]
fn parameter_real_is_its_own_value_by_a_path() {
    assert_eq!(module("parameter real q = m.q;"), [itself(2, 20, "q")]);
    assert_eq!(module("parameter real q = m.q + 1.0;"), [itself(2, 20, "q")]);
    let function = "analog function real f; input x; real x; f = x; endfunction";
    assert_eq!(module(&format!("{function}\nparameter real q = f(m.q);")), [itself(3, 22, "q")]);
    assert_eq!(module("parameter real q = $root.m.q;"), [itself(2, 20, "q")]);
}

#[test]
fn parameter_real_in_its_own_range_by_a_path() {
    assert_eq!(module("parameter real q = 1.0 from [0:m.q];"), [itself(2, 32, "q")]);
    assert_eq!(module("parameter real q = 1.0 exclude m.q;"), [itself(2, 32, "q")]);
}

#[test]
fn parameter_real_given_itself_by_a_path() {
    assert_eq!(module("parameter real q = $param_given(m.q) ? 1.0 : 2.0;"), [itself(2, 33, "q")]);
}

/// An integer, a string and a local parameter
#[test]
fn parameter_of_another_type_is_its_own_value_by_a_path() {
    assert_eq!(module("parameter integer q = m.q;"), [itself(2, 23, "q")]);
    assert_eq!(module("parameter string q = m.q;"), [itself(2, 22, "q")]);
    assert_eq!(module("localparam real q = m.q;"), [itself(2, 21, "q")]);
}

/// A parameter of a named block, by the path of the block
#[test]
fn parameter_of_a_block_is_its_own_value_by_a_path() {
    let text = "module m;\nreal x;\nanalog begin : blk\nparameter real q = blk.q;\nx = q;\nend\n\
                endmodule\n";
    assert_eq!(errors(text), [itself(4, 20, "q")]);
}

// An element of an array parameter that reads itself: the elements are defined one after
// the other, each with its own value and all with the range of the array

/// The first element, the last one, and one that a later element reads too
#[test]
fn element_of_an_array_parameter_is_its_own_value() {
    assert_eq!(module("parameter real arr[0:1] = {arr[0], 1.0};"), [itself(2, 28, "arr[0]")]);
    assert_eq!(module("parameter real arr[0:1] = {1.0, arr[1]};"), [itself(2, 33, "arr[1]")]);
    assert_eq!(
        module("parameter real arr[0:2] = {1.0, arr[1], arr[1]};"),
        [itself(2, 33, "arr[1]")]
    );
}

/// In an expression, as the argument of a function, in a value of `?:`, by an index that
/// is a constant expression, and twice
#[test]
fn element_of_an_array_parameter_in_its_own_value() {
    assert_eq!(module("parameter real arr[0:1] = {arr[0] + 1.0, 1.0};"), [itself(2, 28, "arr[0]")]);
    let function = "analog function real f; input x; real x; f = x; endfunction";
    assert_eq!(
        module(&format!("{function}\nparameter real arr[0:1] = {{f(arr[0]), 1.0}};")),
        [itself(3, 30, "arr[0]")]
    );
    assert_eq!(module("parameter real arr[0:1] = {abs(arr[0]), 1.0};"), [itself(2, 32, "arr[0]")]);
    assert_eq!(
        module("parameter real arr[0:1] = {1 ? arr[0] : 2.0, 1.0};"),
        [itself(2, 32, "arr[0]")]
    );
    assert_eq!(module("parameter real arr[0:1] = {arr[1 - 1], 1.0};"), [itself(2, 28, "arr[0]")]);
    assert_eq!(module("parameter real arr[0:1] = {arr[0], arr[0]};"), [itself(2, 28, "arr[0]")]);
}

#[test]
fn element_of_an_array_parameter_is_its_own_value_by_a_path() {
    assert_eq!(module("parameter real arr[0:1] = {m.arr[0], 1.0};"), [itself(2, 28, "arr[0]")]);
}

/// The value is an assignment pattern
#[test]
fn element_of_an_array_parameter_is_its_own_value_in_a_pattern() {
    assert_eq!(module("parameter real arr[0:1] = '{arr[0], 1.0};"), [itself(2, 29, "arr[0]")]);
}

/// The range of the array names an element: that element reads itself, and the one after
/// it reads an element that is defined before
#[test]
fn element_of_an_array_parameter_in_the_range_of_the_array() {
    assert_eq!(
        module("parameter real arr[0:1] = {1.0, 2.0} from [0:arr[0]];"),
        [itself(2, 46, "arr[0]")]
    );
    assert_eq!(
        module("parameter real arr[0:1] = {1.0, 2.0} exclude arr[0];"),
        [itself(2, 46, "arr[0]")]
    );
}

/// The range of the array names its last element: the element before it reads one that is
/// defined afterwards, as before, and the last one reads itself
#[test]
fn last_element_of_an_array_parameter_in_the_range_of_the_array() {
    assert_eq!(
        module("parameter real arr[0:1] = {1.0, 2.0} exclude arr[1];"),
        [afterwards(2, 46, "arr[0]", "arr[1]"), itself(2, 46, "arr[1]")]
    );
    assert_eq!(
        module("parameter real arr[0:1] = {1.0, 2.0} from [arr[1]:10];"),
        [afterwards(2, 44, "arr[0]", "arr[1]"), itself(2, 44, "arr[1]")]
    );
}

/// `$param_given` of the array in the value of its first element
#[test]
fn array_parameter_given_itself() {
    assert_eq!(
        module("parameter real arr[0:1] = {$param_given(arr) ? 1.0 : 2.0, 1.0};"),
        [itself(2, 41, "arr[0]")]
    );
}

/// An array of integers and an array of strings
#[test]
fn element_of_an_array_parameter_of_another_type_is_its_own_value() {
    assert_eq!(module("parameter integer arr[0:1] = {arr[0], 1};"), [itself(2, 31, "arr[0]")]);
    assert_eq!(module("parameter string arr[0:1] = {arr[0], \"x\"};"), [itself(2, 30, "arr[0]")]);
}

/// The element is among those that the expression reads: an index that selects when the
/// module is set up, the array as a whole, `$param_given` of the array in the value of a
/// later element, and an element of an array with two ranges
#[test]
fn element_of_an_array_parameter_reads_itself_with_its_array() {
    assert_eq!(
        module("parameter integer k = 0;\nparameter real arr[0:1] = {1.0, arr[k]};"),
        [itself(3, 33, "arr[1]")]
    );
    let function =
        "analog function real fsum; input v; real v[0:1]; fsum = v[0] + v[1]; endfunction";
    assert_eq!(
        module(&format!("{function}\nparameter real arr[0:1] = {{1.0, fsum(arr)}};")),
        [itself(3, 38, "arr[1]")]
    );
    assert_eq!(
        module("parameter real arr[0:1] = {1.0, $param_given(arr) ? 1.0 : 2.0};"),
        [itself(2, 46, "arr[1]")]
    );
    assert_eq!(
        module("parameter real a2[0:1][0:1] = '{'{a2[0][0], 1.0}, '{2.0, 3.0}};"),
        [itself(2, 35, "a2[0][0]")]
    );
}

// What stays as it is

/// A parameter that is declared before, in the value and in the range, with a type and
/// without, and asked for with `$param_given`
#[test]
fn earlier_parameter_is_read() {
    assert_eq!(module("parameter real p = 2.0;\nparameter real q = p from [0:p];"), NONE);
    assert_eq!(module("parameter p = 2.0;\nparameter q = p from [0:p];"), NONE);
    assert_eq!(
        module("parameter real p = 1.0;\nparameter real q = $param_given(p) ? p : 2.0;"),
        NONE
    );
}

/// A parameter that is declared after
#[test]
fn later_parameter_is_refused() {
    assert_eq!(module("parameter p = q;\nparameter q = 1.5;"), [afterwards(2, 15, "p", "q")]);
    assert_eq!(
        module("parameter real p = q;\nparameter real q = p;"),
        [afterwards(2, 20, "p", "q")]
    );
}

/// The value calls a function that reads the parameter
#[test]
fn function_of_the_value_reads_the_parameter() {
    let function = "analog function real f; input a; real a; f = a * p; endfunction";
    assert_eq!(module(&format!("{function}\nparameter real p = f(1.0);")), NONE);
    assert_eq!(module(&format!("{function}\nparameter p = f(1.0);")), NONE);
}

/// A parameter with a declared type whose value is its own alias: the parameter itself,
/// as without a declared type ("The alias_identifier shall not occur anywhere else in the
/// module", Verilog-AMS 2023, 3.4.7)
#[test]
fn parameter_real_is_its_own_alias() {
    assert_eq!(module("parameter real p = a;\naliasparam a = p;"), [own_alias(2, 20, "p", "a")]);
    assert_eq!(module("parameter integer p = a;\naliasparam a = p;"), [own_alias(2, 23, "p", "a")]);
    assert_eq!(module("parameter string p = a;\naliasparam a = p;"), [own_alias(2, 22, "p", "a")]);
}

/// A parameter with a declared type that reads its own alias in the range, with
/// `$param_given`, by the path of the alias, and through an alias of the alias
#[test]
fn parameter_real_reads_its_own_alias() {
    assert_eq!(
        module("parameter real p = 1.0 from [0:al];\naliasparam al = p;"),
        [own_alias(2, 32, "p", "al")]
    );
    assert_eq!(
        module("parameter real p = $param_given(al) ? 1.0 : 2.0;\naliasparam al = p;"),
        [own_alias(2, 33, "p", "al")]
    );
    assert_eq!(
        module("parameter real p = m.al;\naliasparam al = p;"),
        [own_alias(2, 20, "p", "al")]
    );
    assert_eq!(
        module("parameter real p = a2;\naliasparam a1 = p;\naliasparam a2 = a1;"),
        [own_alias(2, 20, "p", "a2")]
    );
}

/// The alias of another parameter, which is declared before, is read as that parameter:
/// with a declared type and without one, in the value and in the range
#[test]
fn parameter_reads_the_alias_of_another_parameter() {
    let other = "parameter real q = 1.0;\naliasparam aq = q;";
    assert_eq!(module(&format!("{other}\nparameter real p = aq;")), NONE);
    assert_eq!(module(&format!("{other}\nparameter integer k = 1 from [0:aq];")), NONE);
    assert_eq!(module(&format!("{other}\nparameter u = aq;")), NONE);
}

/// An element of an array parameter that reads itself, and one that reads the element
/// before it
#[test]
fn element_of_an_array_parameter_reads_an_element() {
    assert_eq!(module("parameter real arr[0:1] = {arr[0], 1.0};"), [itself(2, 28, "arr[0]")]);
    assert_eq!(module("parameter real arr[0:1] = {1.0, arr[0]};"), NONE);
}

/// Another parameter that is declared before, by its path, and the elements of another
/// array and of the rows before in an array with two ranges
#[test]
fn earlier_parameter_is_read_by_a_path() {
    assert_eq!(module("parameter real p = 1.0;\nparameter real q = m.p;"), NONE);
    assert_eq!(
        module(
            "parameter real brr[0:1] = {1.0, 2.0};\n\
             parameter real arr[0:1] = {brr[0], brr[1]};\n\
             parameter real q = brr[1] + m.brr[0];"
        ),
        NONE
    );
    assert_eq!(
        module("parameter real a2[0:1][0:1] = '{'{1.0, 2.0}, '{a2[0][0], a2[0][1]}};"),
        NONE
    );
}

/// A parameter of the same name in another scope is another parameter: that of the module
/// read in a named block and in an analog function, and that of another block
#[test]
fn parameter_of_the_same_name_in_another_scope_is_read() {
    let text = "module m;\nparameter real q = 2.0;\nreal x;\nanalog begin : blk\n\
                parameter real q = m.q;\nx = q;\nend\nendmodule\n";
    assert_eq!(errors(text), NONE);
    let text = "module m;\nparameter real q = 1.0;\nanalog function real f; input v; real v; \
                parameter real q = m.q; f = v * q; endfunction\nendmodule\n";
    assert_eq!(errors(text), NONE);
    let text = "module m;\nreal x;\nanalog begin : b1\nparameter real q = 1.0;\nx = q;\nend\n\
                analog begin : b2\nparameter real q = b1.q;\nx = q;\nend\nendmodule\n";
    assert_eq!(errors(text), NONE);
}

/// A parameter that is declared after, by its path: of another name, of the same name in
/// a named block, and an element
#[test]
fn later_parameter_is_refused_by_a_path() {
    assert_eq!(
        module("parameter real q = m.p;\nparameter real p = 1.0;"),
        [afterwards(2, 20, "q", "p")]
    );
    let text = "module m;\nparameter real q = blk.q;\nreal x;\nanalog begin : blk\n\
                parameter real q = 2.0;\nx = q;\nend\nendmodule\n";
    assert_eq!(errors(text), [afterwards(2, 20, "q", "q")]);
    assert_eq!(
        module("parameter real arr[0:1] = {m.arr[1], 1.0};"),
        [afterwards(2, 28, "arr[0]", "arr[1]")]
    );
}

/// An element that is defined after, by its index and by an index that selects when the
/// module is set up
#[test]
fn later_element_of_the_array_is_refused() {
    assert_eq!(
        module("parameter real arr[0:1] = {arr[1], 1.0};"),
        [afterwards(2, 28, "arr[0]", "arr[1]")]
    );
    assert_eq!(
        module("parameter integer k = 0;\nparameter real arr[0:1] = {arr[k], 1.0};"),
        [afterwards(3, 28, "arr[0]", "arr[1]")]
    );
}

/// The array as a whole in the value of its first element, and as the value
#[test]
fn array_parameter_as_a_whole_is_refused() {
    let function =
        "analog function real fsum; input v; real v[0:1]; fsum = v[0] + v[1]; endfunction";
    assert_eq!(
        module(&format!("{function}\nparameter real arr[0:1] = {{fsum(arr), 1.0}};")),
        [afterwards(3, 33, "arr[0]", "arr")]
    );
    assert_eq!(
        module("parameter real arr[0:1] = arr;"),
        [(2, 16, "the default of an array parameter is not an assignment pattern".to_owned())]
    );
}

/// The name of the parameter in the text of a macro and as the argument of one
#[test]
fn parameter_real_is_its_own_value_by_a_macro() {
    let text = "`define Q q\nmodule m;\nparameter real q = `Q;\nendmodule\n";
    assert_eq!(errors(text), [itself(1, 11, "q")]);
    let text = "`define ID(x) x\nmodule m;\nparameter real q = `ID(q);\nendmodule\n";
    assert_eq!(errors(text), [itself(3, 24, "q")]);
}

/// A bit of an integer, a character of a string and a method of a string are no
/// expressions: the error is that one
#[test]
fn part_of_the_parameter_is_no_expression() {
    assert_eq!(
        module("parameter integer q = q[0];"),
        [(2, 23, "invalid bus bit-select".to_owned())]
    );
    assert_eq!(
        module("parameter string s = s[0];"),
        [(2, 22, "invalid bus bit-select".to_owned())]
    );
    assert_eq!(
        module("parameter string s = s.substr(0, 1);"),
        [(2, 22, "expected a scope but found parameter 's'".to_owned())]
    );
}

// An alias

#[test]
fn alias_of_itself() {
    assert_eq!(module("parameter real p = 1.0;\naliasparam q = q;"), [alias_cycle(3, "q")]);
}

#[test]
fn aliases_ring_of_two() {
    assert_eq!(
        module("aliasparam a = b;\naliasparam b = a;"),
        [alias_cycle(2, "a"), alias_cycle(3, "b")]
    );
}

#[test]
fn aliases_ring_of_three() {
    assert_eq!(
        module("aliasparam a = b;\naliasparam b = c;\naliasparam c = a;"),
        [alias_cycle(2, "a"), alias_cycle(3, "b"), alias_cycle(4, "c")]
    );
}

/// An alias that leads into a ring ends in it
#[test]
fn alias_into_a_ring() {
    assert_eq!(
        module("aliasparam z = a;\naliasparam a = b;\naliasparam b = a;"),
        [alias_cycle(2, "z"), alias_cycle(3, "a"), alias_cycle(4, "b")]
    );
}

/// An alias of a parameter, and an alias of an alias that ends at a parameter
#[test]
fn alias_that_ends_at_a_parameter() {
    assert_eq!(module("parameter real p = 1.0;\naliasparam a = p;"), NONE);
    assert_eq!(module("parameter real p = 1.0;\naliasparam a = b;\naliasparam b = p;"), NONE);
}

// A discipline: the binding names a nature (Verilog-AMS 2023, Syntax 3-5), and the error
// of the syntax is the only one

#[test]
fn discipline_potential_is_its_own_potential() {
    let text = "discipline d;\n  potential d.potential;\nenddiscipline\nmodule m;\nendmodule\n";
    assert_eq!(errors(text), [nature_identifier(2, 13)]);
}

#[test]
fn discipline_flow_is_its_own_flow() {
    let text = "discipline d;\n  flow d.flow;\nenddiscipline\nmodule m;\nendmodule\n";
    assert_eq!(errors(text), [nature_identifier(2, 8)]);
}

#[test]
fn discipline_potential_and_flow_are_each_other() {
    let text = "discipline d;\n  potential d.flow;\n  flow d.potential;\nenddiscipline\n\
                module m;\nendmodule\n";
    assert_eq!(errors(text), [nature_identifier(2, 13), nature_identifier(3, 8)]);
}

#[test]
fn two_disciplines_name_each_other() {
    let text = "discipline d1;\n  potential d2.potential;\nenddiscipline\n\
                discipline d2;\n  potential d1.potential;\nenddiscipline\nmodule m;\nendmodule\n";
    assert_eq!(errors(text), [nature_identifier(2, 13), nature_identifier(5, 13)]);
}

#[test]
fn discipline_flow_is_its_own_potential() {
    let text = format!(
        "{VOLTAGE}discipline d;\n  potential Voltage;\n  flow d.potential;\nenddiscipline\n\
         module m;\nendmodule\n"
    );
    assert_eq!(errors(&text), [nature_identifier(4, 8)]);
}

/// A net of the discipline is used: the error of the binding comes first and once
#[test]
fn discipline_potential_is_its_own_potential_and_is_used() {
    let text = "discipline d;\n  potential d.potential;\nenddiscipline\n\
                module m(a);\ninout a;\nd a;\nanalog V(a) <+ 0;\nendmodule\n";
    let errors = errors(text);
    assert_eq!(errors.first(), Some(&nature_identifier(2, 13)), "{errors:?}");
    let bindings = errors.iter().filter(|error| error.2 == "illegal nature identifier").count();
    assert_eq!(bindings, 1, "{errors:?}");
}

/// The slot of another discipline, which has a nature there
#[test]
fn discipline_potential_is_that_of_another_discipline() {
    let text = format!(
        "{VOLTAGE}discipline d1;\n  potential Voltage;\nenddiscipline\n\
         discipline d2;\n  potential d1.potential;\nenddiscipline\nmodule m;\nendmodule\n"
    );
    assert_eq!(errors(&text), [nature_identifier(6, 13)]);
}

/// The slot of another discipline, which has no nature there, and of a discipline that
/// is not declared
#[test]
fn discipline_potential_is_an_empty_slot() {
    let text = "nature Current; units = \"A\"; access = I; abstol = 1e-12; endnature\n\
                discipline d1;\n  flow Current;\nenddiscipline\n\
                discipline d2;\n  potential d1.potential;\nenddiscipline\nmodule m;\nendmodule\n";
    assert_eq!(errors(text), [nature_identifier(6, 13)]);
    let text = "discipline d2;\n  potential nope.potential;\nenddiscipline\nmodule m;\nendmodule\n";
    assert_eq!(errors(text), [nature_identifier(2, 13)]);
}

/// The parent of a nature is the slot of a discipline that is bound to the nature
#[test]
fn nature_parent_is_the_slot_of_its_discipline() {
    let text = "nature N : d.potential; endnature\ndiscipline d;\n  potential N;\nenddiscipline\n\
                module m;\nendmodule\n";
    assert_eq!(errors(text), [(1, 1, "parent chain of nature 'N' forms a cycle".to_owned())]);
}
