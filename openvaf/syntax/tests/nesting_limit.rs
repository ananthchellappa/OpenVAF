//! The syntax tree of a source is at most 10,000 nodes deep. A source whose tree would be
//! deeper has one error, and its tree is the file with one error node that holds every
//! token: no later step reads a part of it. The standard has no limit of the nesting;
//! this one is that of the compiler, whose steps behind the parser call themselves once
//! for each level.
//!
//! The trees are measured: each text here has the number of repetitions with which its
//! tree is as deep as the limit allows, and then one more.

mod sources;

use sources::Sources;
use syntax::{preprocess, SourceFile, WalkEvent};

const TOO_DEEP: &str = "the source is nested more than 10000 levels deep";

/// The module `m(a, b)` with the parameter `p`, the variable `x` and the statement
fn module(stmt: &str) -> String {
    format!(
        "module m(a, b);\ninout a, b;\nelectrical a, b;\nparameter real p = 1.0;\nreal x;\n\
         analog begin\nx = 0.0;\n{stmt}\nI(a, b) <+ x;\nend\nendmodule\n"
    )
}

/// What the parser makes of a text
struct Parsed {
    /// The errors, as they are printed and as they are
    errors: Vec<(String, String)>,
    /// The nodes of the tree that are in one another
    depth: usize,
    /// Whether the tree has the text
    whole: bool,
}

/// Parses `text` on a thread with a stack for the 10,001 levels that the parser goes down
fn parse(text: String) -> Parsed {
    let parse = move || {
        let (sources, file) = Sources::with_file("/nesting_limit.va", &text);
        let preprocess = preprocess(&sources, file);
        let parse = SourceFile::parse(&sources, file, &preprocess);
        let errors =
            parse.errors().iter().map(|err| (err.to_string(), format!("{err:?}"))).collect();
        let root = parse.syntax_node();
        let (mut depth, mut open) = (0, 0);
        for event in root.preorder() {
            match event {
                WalkEvent::Enter(_) => {
                    open += 1;
                    depth = depth.max(open);
                }
                WalkEvent::Leave(_) => open -= 1,
            }
        }
        Parsed { errors, depth, whole: root.text() == text.as_str() }
    };
    std::thread::Builder::new().stack_size(256 << 20).spawn(parse).unwrap().join().unwrap()
}

/// `count` repetitions of a construct around the value `l`, or with the condition `c`
fn stmt(form: &str, count: usize, l: &str, c: &str) -> String {
    match form {
        "sum" => format!("x = {l}{};", format!(" + {l}").repeat(count - 1)),
        "parentheses" => format!("x = {}{l}{};", "(".repeat(count), ")".repeat(count)),
        "unary" => format!("x = {}{l};", "- ".repeat(count)),
        "conditional" => format!("x = {}0.0;", format!("{c} ? 1.0 : ").repeat(count)),
        "calls" => format!("x = {}{l}{};", "exp(".repeat(count), ")".repeat(count)),
        "braces" => format!("x = {}{l}{};", "{".repeat(count), "}".repeat(count)),
        "blocks" => format!("{}x = {l};{}", "begin ".repeat(count), " end".repeat(count)),
        "ifs" => format!("{}x = {l};", format!("if ({c}) ").repeat(count)),
        _ => unreachable!(),
    }
}

const CONSTANT: (&str, &str) = ("1.0", "x > 0.0");
const POTENTIAL: (&str, &str) = ("V(a, b)", "V(a, b) > 0.0");
const PARAMETER: (&str, &str) = ("p", "p > 0.0");

/// A construct, what is at its bottom, and the repetitions with which the tree is as
/// deep as the limit allows
const AT_THE_LIMIT: [(&str, (&str, &str), usize); 24] = [
    ("sum", CONSTANT, 9994),
    ("sum", POTENTIAL, 9991),
    ("sum", PARAMETER, 9993),
    ("parentheses", CONSTANT, 9993),
    ("parentheses", POTENTIAL, 9990),
    ("parentheses", PARAMETER, 9992),
    ("unary", CONSTANT, 9993),
    ("unary", POTENTIAL, 9990),
    ("unary", PARAMETER, 9992),
    ("conditional", CONSTANT, 9991),
    ("conditional", POTENTIAL, 9989),
    ("conditional", PARAMETER, 9991),
    ("calls", CONSTANT, 4996),
    ("calls", POTENTIAL, 4995),
    ("calls", PARAMETER, 4996),
    ("braces", CONSTANT, 9993),
    ("braces", POTENTIAL, 9990),
    ("braces", PARAMETER, 9992),
    ("blocks", CONSTANT, 9992),
    ("blocks", POTENTIAL, 9990),
    ("blocks", PARAMETER, 9992),
    ("ifs", CONSTANT, 9992),
    ("ifs", POTENTIAL, 9990),
    ("ifs", PARAMETER, 9992),
];

/// A product that is the first operand of a sum that is the first operand of a comparison
fn chains(count: usize) -> String {
    format!("x = p{}{}{};", " * p".repeat(count - 1), " + p".repeat(count), " < p".repeat(count))
}

/// `(exp(... + 1.0 + 1.0 + 1.0 + 1.0 + 1.0 + 1.0 + 1.0))` in one another
fn wrapped(count: usize) -> String {
    let close = format!("{}))", " + 1.0".repeat(7));
    format!("x = {}1.0{};", "(exp(".repeat(count), close.repeat(count))
}

/// As many blocks in one another, with a value in one pair of parentheses more
fn blocks_and_parentheses(count: usize) -> String {
    format!(
        "{}x = {}1.0{};{}",
        "begin ".repeat(count),
        "(".repeat(count + 1),
        ")".repeat(count + 1),
        " end".repeat(count)
    )
}

/// A hierarchical name
fn path(count: usize) -> String {
    let names: Vec<String> = (0..count).map(|i| format!("b{i}")).collect();
    format!("x = {};", names.join("."))
}

/// A conditional expression with as many in one another on both sides
fn conditional_on_both_sides(count: usize) -> String {
    let c = "x > 0.0";
    let second = format!("{}1.0{}", format!("{c} ? ").repeat(count), " : 0.0".repeat(count));
    format!("x = {c} ? {second} : {}0.0;", format!("{c} ? 1.0 : ").repeat(count))
}

/// The index of an element in the index of an element
fn indices(count: usize) -> String {
    format!("x = {}0{};", "x[".repeat(count), "]".repeat(count))
}

/// An assignment pattern with a replication in each
fn replications(count: usize) -> String {
    format!("x = {}1.0{};", "'{2{".repeat(count), "}}".repeat(count))
}

/// Attribute instances in one another, which is an error by itself
fn attributes(count: usize) -> String {
    format!("{}a = 1{} x = 1.0;", "(* ".repeat(count), " *)".repeat(count))
}

/// Constructs of several kinds, with the repetitions at the limit and the depth of the
/// tree with them where it is not 10,000
const MIXED_AT_THE_LIMIT: [(&str, fn(usize) -> String, usize, usize); 8] = [
    // 7 + 3 * 3331
    ("chains", chains, 3331, 10_000),
    // 7 + 10 * 999
    ("wrapped", wrapped, 999, 9997),
    // 6 + 4996 + 4997 + 1
    ("blocks and parentheses", blocks_and_parentheses, 4996, 10_000),
    // PATH_EXPR is node 7, then a PATH for each name
    ("path", path, 9993, 10_000),
    // 10 + 9990
    ("conditional on both sides", conditional_on_both_sides, 9990, 10_000),
    // a BIT_SELECT_EXPR each, then the LITERAL
    ("indices", indices, 9993, 10_000),
    // ARRAY_EXPR, REPLICATION, ARRAY_EXPR each, then the LITERAL
    ("replications", replications, 3331, 10_000),
    // the statement is node 5; an ATTR_LIST each, and an ATTR with its value in the last
    ("attributes", attributes, 9993, 10_000),
];

/// The tree of each text at the limit is as deep as the limit, and has no error
#[test]
fn trees_at_the_limit() {
    for (form, (l, c), count) in AT_THE_LIMIT {
        let parsed = parse(module(&stmt(form, count, l, c)));
        let errors: Vec<_> = parsed.errors.iter().map(|(err, _)| err).collect();
        assert!(errors.is_empty(), "{form} of {l}: {errors:?}");
        // a call is two nodes
        let depth = if (form, l) == ("calls", "1.0") { 9999 } else { 10_000 };
        assert_eq!(parsed.depth, depth, "{form} of {l}");
        assert!(parsed.whole, "{form} of {l}");
    }
}

#[test]
fn mixed_trees_at_the_limit() {
    for (form, text, count, depth) in MIXED_AT_THE_LIMIT {
        let parsed = parse(module(&text(count)));
        let errors: Vec<_> = parsed.errors.iter().map(|(err, _)| err).collect();
        if form == "attributes" {
            assert_eq!(errors, ["attribute instances cannot be nested"]);
        } else {
            assert!(errors.is_empty(), "{form}: {errors:?}");
        }
        assert_eq!(parsed.depth, depth, "{form}");
        assert!(parsed.whole, "{form}");
    }
}

/// `text` has the one error, and its tree is the file with one error node
fn too_deep(name: &str, text: String) -> String {
    let parsed = parse(text);
    let errors: Vec<_> = parsed.errors.iter().map(|(err, _)| err.as_str()).collect();
    assert_eq!(errors, [TOO_DEEP], "{name}");
    assert_eq!(parsed.depth, 2, "{name}");
    assert!(parsed.whole, "{name}");
    parsed.errors[0].1.clone()
}

/// One repetition more than the limit allows
#[test]
fn trees_one_level_over_the_limit() {
    for (form, (l, c), count) in AT_THE_LIMIT {
        too_deep(&format!("{form} of {l}"), module(&stmt(form, count + 1, l, c)));
    }
    for (form, text, count, _) in MIXED_AT_THE_LIMIT {
        too_deep(form, module(&text(count + 1)));
    }
}

/// The error is at the token with which the node begins that is one too deep: the number
/// in 9,994 pairs of parentheses, and the first term of a sum, which is the innermost of
/// its operands
#[test]
fn place_of_the_error() {
    let text = module(&stmt("parentheses", 9994, "1.0", ""));
    let start = text.find("x = (").unwrap() + 4 + 9994;
    let err = too_deep("parentheses", text);
    assert_eq!(err, format!("NestingLimit {{ range: {start}..{} }}", start + 3));

    let text = module(&stmt("sum", 9995, "1.0", ""));
    let start = text.find("x = 1.0 +").unwrap() + 4;
    let err = too_deep("sum", text);
    assert_eq!(err, format!("NestingLimit {{ range: {start}..{} }}", start + 3));
}

/// An error of the syntax in front of the statement that is too deep, and one behind it:
/// the one error of the nesting is all that is said of the file
#[test]
fn other_errors_are_not_reported() {
    let deep = stmt("parentheses", 10_100, "1.0", "");
    too_deep("error in front", module(&format!("x = ;\n{deep}")));
    too_deep("error behind", module(&format!("{deep}\nx = ;")));
}

/// A second module in front of the one that is too deep, and one behind it
#[test]
fn other_modules_are_not_read() {
    let second = "module n(a, b);\ninout a, b;\nelectrical a, b;\nanalog I(a, b) <+ V(a, b);\n\
                  endmodule\n";
    let deep = module(&stmt("sum", 10_100, "p", ""));
    too_deep("module in front", format!("{second}{deep}"));
    too_deep("module behind", format!("{deep}{second}"));
}
