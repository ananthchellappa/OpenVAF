//! The place in the file of a node of the syntax tree that is made of two arguments of a
//! macro which the text of the macro swaps: the first token of the node stands behind its
//! last one in the file. Its span is what stands between the two, and making it does not
//! panic. (Before, `Parse::to_ctx_span` made a range that begins behind its end:
//! "assertion failed: start.raw <= end.raw".)

mod sources;

use sources::Sources;
use syntax::ast::{self, AstNode};
use syntax::{preprocess, SourceFile};

/// The macro whose text has its two arguments in the other order
const SWAP: &str = "`define SW(x, y) y x\n";

/// What the spans of the nodes of the kind `N` hold in the file `text`
fn spans<N: AstNode>(text: &str) -> Vec<String> {
    let (sources, file) = Sources::with_file("/span_swapped_arguments.va", text);
    let preprocess = preprocess(&sources, file);
    let parse = SourceFile::parse(&sources, file, &preprocess);
    let nodes = parse.syntax_node().descendants().filter_map(N::cast);
    nodes
        .map(|node| {
            let span = parse.to_file_span(node.syntax().text_range(), &preprocess.sm);
            text[span.range].to_owned()
        })
        .collect()
}

/// The name of the function is the second argument, its arguments are in the first one
#[test]
fn call_of_swapped_arguments() {
    let text =
        format!("{SWAP}module m;\nreal x;\nanalog x = `SW((1.0, 2.0, 3.0);, pow)\nendmodule\n");
    assert_eq!(spans::<ast::Call>(&text), [";, "]);
}

/// The bracket that opens the range is the second argument, its bounds are in the first
#[test]
fn range_of_swapped_arguments() {
    let text = format!("{SWAP}module m;\nparameter real q = 1 from `SW(2:1];, [)\nendmodule\n");
    assert_eq!(spans::<ast::Range>(&text), [";, "]);
}

/// A node that is written in one piece, and one in one argument of the macro: its text
#[test]
fn nodes_in_the_order_of_the_file() {
    let text = "module m;\nreal x;\nanalog x = pow(1.0, 2.0);\nendmodule\n";
    assert_eq!(spans::<ast::Call>(text), ["pow(1.0, 2.0)"]);
    let text =
        format!("{SWAP}module m;\nreal x;\nanalog x = `SW(pow(1.0, 2.0);, 3.0 +)\nendmodule\n");
    assert_eq!(spans::<ast::Call>(&text), ["pow(1.0, 2.0)"]);
}
