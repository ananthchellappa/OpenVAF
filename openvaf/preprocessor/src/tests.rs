use std::sync::Arc;
use std::{cell::RefCell, path::PathBuf};

use expect_test::expect_file;
use tokens::parser::SyntaxKind;
use vfs::{FileId, Vfs, VfsPath};

use crate::{preprocess, Preprocess, SourceProvider};

struct TestSourceProvider {
    vfs: RefCell<Vfs>,
    include_dirs: Arc<[VfsPath]>,
    macro_flags: Arc<[Arc<str>]>,
}

impl TestSourceProvider {
    pub fn new(mut include_dirs: Vec<VfsPath>) -> Self {
        let mut vfs = Vfs::default();
        vfs.insert_std_lib();
        include_dirs.push(VfsPath::new_virtual_path("/std".to_owned()));
        Self {
            vfs: RefCell::new(vfs),
            include_dirs: Arc::from(include_dirs),
            macro_flags: Arc::new([]),
        }
    }

    /// The macros of the command line: `NAME` and `NAME=VALUE`
    fn with_macro_flags(mut self, flags: &[&str]) -> Self {
        self.vfs.borrow_mut().insert_command_line_macros(flags.iter().copied());
        self.macro_flags = flags.iter().map(|flag| Arc::from(*flag)).collect();
        self
    }
}

impl SourceProvider for TestSourceProvider {
    fn include_dirs(&self, _root_file: FileId) -> Arc<[VfsPath]> {
        self.include_dirs.clone()
    }

    fn macro_flags(&self, _file_root: FileId) -> Arc<[Arc<str>]> {
        self.macro_flags.clone()
    }

    fn file_text(&self, file: FileId) -> Result<Arc<str>, crate::FileReadError> {
        let vfs = self.vfs.borrow();
        vfs.file_contents(file).map(Arc::from)
    }

    fn file_path(&self, file: FileId) -> VfsPath {
        self.vfs.borrow().file_path(file)
    }

    fn file_id(&self, path: VfsPath) -> FileId {
        self.vfs.borrow_mut().ensure_file_id(path)
    }
}

fn check_prepocessor(sources: TestSourceProvider, root_file: FileId, test_name: &'static str) {
    let Preprocess { ts, diagnostics, sm, .. } = preprocess(&sources, root_file);
    assert_eq!(diagnostics.as_slice(), &[]);
    let actual_tokens: String = ts.iter().map(|token| format!("{:?}\n", token.kind,)).collect();
    let expected = PathBuf::from(".").join("test_data").join(format!("{}.tokens", test_name));
    expect_file![expected].assert_eq(&actual_tokens);

    let vfs = sources.vfs.borrow();
    let actual_content: String = ts
        .iter()
        .map(|token| {
            let filespan = token.span.to_file_span(&sm);
            let src = vfs.file_contents(filespan.file).unwrap();
            &src[filespan.range]
        })
        .collect();

    let expected = PathBuf::from(".").join("test_data").join(format!("{}_expanded.va", test_name));
    expect_file![expected].assert_eq(&actual_content);
}

fn check_prepocessor_single_file(src: &str, test_name: &'static str) {
    let sources = TestSourceProvider::new(vec![]);
    let file =
        sources.vfs.borrow_mut().add_virt_file("/macro_expansion_test.va", src.to_owned().into());
    check_prepocessor(sources, file, test_name)
}

#[test]
pub fn smoke_test() {
    const SRC: &str = r#"
`define test5(x,y) (x)+(y)
`ifdef test1 ERROR
`endif
`define test2
`ifdef test2 OK1
`endif,
    `ifdef test2 OK2,`define test3 OK3\
OK3L
    `endif
`ifdef test4 ERROR
`else
`define test7(x,y,z) \
/* foo */ \
x*(y%z)\
/* bar */
SMS__
`endif

`ifndef test4
`define test4 OK4
                                            `endif
`test3

,

`ifndef test4
ERROR
`else
`test4
`endif
`test5(Sum1,Sum2)
`define test6(x,y,z) `test5(`test7(x,y,z),f(x/y)*z)
`test6(a,b,c)
"#;

    check_prepocessor_single_file(SRC, "smoke_test")
}

/// `-D WIDTH=6 -D FLAG "-D SUM(x,y)=(x)+(y)"`: a macro of the command line with a text is
/// defined before the file is read, one without a text is defined and expands to nothing.
#[test]
fn command_line_macros() {
    const SRC: &str = r#"
`ifndef WIDTH
`define WIDTH 4
`endif
`ifndef OTHER
`define OTHER 3
`endif
[0:`WIDTH-1] `OTHER
`ifdef FLAG
flag `FLAG;
`endif
`SUM(a,`WIDTH)
"#;
    let sources =
        TestSourceProvider::new(vec![]).with_macro_flags(&["WIDTH=6", "FLAG", "SUM(x,y)=(x)+(y)"]);
    let file =
        sources.vfs.borrow_mut().add_virt_file("/macro_expansion_test.va", SRC.to_owned().into());
    check_prepocessor(sources, file, "command_line_macros")
}

#[test]
fn whitespaces() {
    check_prepocessor_single_file(
        r#"
        `define FOO BAR
        // foo
        `define TEST `FOO\
        BAR
        "#,
        "whitespaces",
    )
}

#[test]
fn condition_enabled() {
    check_prepocessor_single_file(
        r#"
`ifdef DISABLE_STROBE
	`define STROBE(X)
	`define STROBE2(X,Y)
`else
	`define STROBE(X) $strobe(X)
	`define STROBE2(X,Y) $strobe(X,Y)
`endif

`STROBE(foo)
`STROBE2(bar,test)

        "#,
        "condition_enabled",
    )
}

#[test]
fn condition_disabled() {
    check_prepocessor_single_file(
        r#"
`define DISABLE_STROBE
`ifdef DISABLE_STROBE
	`define STROBE(X)
	`define STROBE2(X,Y)
`else
	`define STROBE(X) $strobe(X)
	`define STROBE2(X,Y) $strobe(X,Y)
`endif

`STROBE(foo)
`STROBE2(bar,test)

        "#,
        "condition_disacled",
    )
}

#[test]
fn source_map_triple_replacement() {
    check_prepocessor_single_file(
        r#"
`include "constants.va"

`define y_fv(fv,y);

`define expLin(result, x);

// foo
"#,
        "source_map_triple_replacement",
    )
}

/// The messages of the preprocessor for `src`
fn diagnostics(src: &str) -> Vec<String> {
    let sources = TestSourceProvider::new(vec![]);
    let file =
        sources.vfs.borrow_mut().add_virt_file("/macro_expansion_test.va", src.to_owned().into());
    preprocess(&sources, file).diagnostics.iter().map(|diagnostic| diagnostic.to_string()).collect()
}

/// The directives of Verilog-AMS 2023, 10.1 that change nothing of an analog block are read
/// with their arguments and leave nothing in the text: the time unit of digital delays,
/// cells, the type of implicit nets, the discipline of discrete signals, the drive of
/// unconnected ports, pragmas, `line, the set of reserved words and `resetall.
///
/// Before, `resetall was a warning and each of the others was "macro '`timescale' has not
/// been declared".
#[test]
fn ignored_directives() {
    check_prepocessor_single_file(
        r#"
`timescale 1ns / 1ps
`celldefine
`default_nettype none
`default_discipline electrical
`default_discipline
`begin_keywords "VAMS-2023"
`pragma protect begin
`pragma reset protect, level = 2
`line 12 "other.va" 1
`unconnected_drive pull1
`nounconnected_drive
`resetall
module m; // kept
`endcelldefine first `celldefine second
`end_keywords
`timescale 10 us/100 ns // a comment after the arguments
`timescale 100s/1fs
`define TS 1ms/1us
`timescale `TS
`ifdef TS `timescale 1ns/1ns `endif third
`ifdef NOT_DEFINED `timescale nonsense `endif fourth
`define HEADER `timescale 1ns/1ps
`define CELL(x) `celldefine x `endcelldefine
`define TWO_LINES `timescale 1ns/1ps \
    `default_nettype none \
    sixth
`HEADER fifth
`CELL(`TWO_LINES)
endmodule
"#,
        "ignored_directives",
    )
}

/// The arguments of such a directive are those of its line and are checked: a line that
/// is not the directive is not dropped without a word.
#[test]
fn directive_arguments() {
    let invalid = [
        ("`timescale", "a time unit and a time precision, as in `timescale 1ns / 1ps"),
        ("`timescale 1ns", "a time unit and a time precision, as in `timescale 1ns / 1ps"),
        ("`timescale 2ns/1ps", "a time unit and a time precision, as in `timescale 1ns / 1ps"),
        ("`timescale 1ns/1xs", "a time unit and a time precision, as in `timescale 1ns / 1ps"),
        (
            "`timescale 1ns/1ps module m;",
            "a time unit and a time precision, as in `timescale 1ns / 1ps",
        ),
        ("`default_nettype", "a net type or none"),
        ("`default_nettype logic", "a net type or none"),
        ("`default_nettype wire wire", "a net type or none"),
        (
            "`default_discipline electrical foo",
            "nothing, a discipline, or a discipline and a qualifier",
        ),
        ("`default_discipline 1", "nothing, a discipline, or a discipline and a qualifier"),
        ("`unconnected_drive", "pull0 or pull1"),
        ("`unconnected_drive pull2", "pull0 or pull1"),
        ("`pragma", "the name of the pragma"),
        ("`pragma 1", "the name of the pragma"),
        ("`line 3 \"a.va\"", "a line number, a file name and a level, as in `line 3 \"file.va\" 1"),
        (
            "`line x \"a.va\" 1",
            "a line number, a file name and a level, as in `line 3 \"file.va\" 1",
        ),
        (
            "`line 3 \"a.va\" 3",
            "a line number, a file name and a level, as in `line 3 \"file.va\" 1",
        ),
        ("`begin_keywords", "a version specifier, as in `begin_keywords \"VAMS-2023\""),
        ("`begin_keywords VAMS-2023", "a version specifier, as in `begin_keywords \"VAMS-2023\""),
        (
            "`default_transition",
            "a transition time that is not negative, as in `default_transition 1n",
        ),
    ];
    for (line, expected) in invalid {
        let name = line.split(' ').next().unwrap();
        // the line that follows is not part of the arguments
        let src = format!("first\n{line}\nlast\n");
        assert_eq!(
            diagnostics(&src),
            [format!("invalid arguments of {name}: expected {expected}")],
            "{line}"
        );
    }

    let valid = [
        "`timescale 1s/1s",
        "`timescale 100 ms / 10 us",
        "`timescale 10ns/1fs /* a comment */",
        "`default_nettype wire",
        "`default_nettype uwire",
        "`default_discipline logic wire",
        "`default_discipline \\escaped.name supply0",
        "`unconnected_drive pull0",
        "`pragma once",
        "`line 1 \"\" 0",
        "`line 4000 \"/a path/file.va\" 2",
        "`begin_keywords \"1364-1995\"",
        "`begin_keywords \"1364-2001\"",
        "`begin_keywords \"1364-2005\"",
        "`begin_keywords \"VAMS-2.3\"",
        "`begin_keywords \"VAMS-2023\"",
    ];
    for line in valid {
        let src = format!("first\n{line}\nlast\n");
        assert_eq!(diagnostics(&src), [] as [String; 0], "{line}");
    }

    // the two that are read and reported
    assert_eq!(
        diagnostics("`begin_keywords \"1800-2017\"\n"),
        ["unknown version specifier \"1800-2017\" of `begin_keywords"]
    );
    assert_eq!(diagnostics("`default_transition 1n\nmodule m; endmodule\n"), [] as [String; 0]);
}

/// The tokens that leave the preprocessor for `src`, each with its text, the messages, and
/// the result
fn expanded_tokens(src: &str) -> (Vec<(SyntaxKind, String)>, Vec<String>, Preprocess) {
    let sources = TestSourceProvider::new(vec![]);
    // a file to include: a directive in it holds for what follows the `include
    let header = "`default_transition 4n\n`define HEADER_TIME 6n\n";
    sources.vfs.borrow_mut().add_virt_file("/times.vams", header.to_owned().into());
    // files that say where they are read
    let place = "// the first line\n`define THERE `__FILE__, `__LINE__\n`__FILE__ `__LINE__;\n\n`__LINE__\n;";
    sources.vfs.borrow_mut().add_virt_file("/dir/place.vams", place.to_owned().into());
    let outer = "`__LINE__ `include \"dir/place.vams\"\n`__FILE__ `__LINE__;\n";
    sources.vfs.borrow_mut().add_virt_file("/outer.vams", outer.to_owned().into());
    let file =
        sources.vfs.borrow_mut().add_virt_file("/default_transition.va", src.to_owned().into());
    let res = preprocess(&sources, file);
    let vfs = sources.vfs.borrow();
    let tokens = res
        .ts
        .iter()
        .map(|token| {
            let text = match res.sm.made_text(token.span.ctx) {
                Some(made) => made[token.span.range].to_owned(),
                None => {
                    let filespan = token.span.to_file_span(&res.sm);
                    vfs.file_contents(filespan.file).unwrap()[filespan.range].to_owned()
                }
            };
            (token.kind, text)
        })
        .collect();
    let messages = res.diagnostics.iter().map(|diagnostic| diagnostic.to_string()).collect();
    (tokens, messages, res)
}

/// The text that leaves the preprocessor for `src`, the messages, and the result
fn expanded(src: &str) -> (String, Vec<String>, Preprocess) {
    let (tokens, messages, res) = expanded_tokens(src);
    (tokens.into_iter().map(|(_, text)| text).collect(), messages, res)
}

/// A macro without formal arguments whose call is followed by a parenthesis: the list is no
/// argument of the macro and stays as it is written, behind the text of the macro. Such a
/// macro names a function (`` `define FUNC max ``) or a part of an expression.
///
/// Before, the commas of the list were lost (`` `FUNC(a, b) `` was `max(a b)`), an empty list
/// was lost as a whole, and each parenthesis had the text of the whole call.
#[test]
fn macro_without_arguments_keeps_the_list() {
    let (tokens, messages, _) = expanded_tokens(
        "`define FUNC max\n\
         `define TWO 2.0\n\
         `define CALL(x) `FUNC(x, 1)\n\
         `define WRAP `FUNC(p, `FUNC(q, r))\n\
         `FUNC(a, b);\n\
         `FUNC(a);\n\
         `FUNC();\n\
         `FUNC(f(a, b), (c), `TWO);\n\
         `FUNC( a , /* b */ b ,c );\n\
         `TWO (a, b);\n\
         `FUNC(a, `FUNC(b, c));\n\
         `CALL(a + 1);\n\
         `WRAP;\n\
         `FUNC(a,);\n\
         `FUNC(,b);\n",
    );
    assert_eq!(messages, [] as [String; 0]);
    // the tokens of each statement, with one blank between two
    let texts: Vec<&str> = tokens
        .iter()
        .filter(|(kind, _)| !kind.is_trivia())
        .map(|(_, text)| text.as_str())
        .collect();
    let statements: Vec<String> = texts
        .split(|text| *text == ";")
        .filter(|statement| !statement.is_empty())
        .map(|statement| statement.join(" "))
        .collect();
    assert_eq!(
        statements,
        [
            "max ( a , b )",
            "max ( a )",
            "max ( )",
            "max ( f ( a , b ) , ( c ) , 2.0 )",
            "max ( a , b , c )",
            "2.0 ( a , b )",
            "max ( a , max ( b , c ) )",
            "max ( a + 1 , 1 )",
            "max ( p , max ( q , r ) )",
            "max ( a , )",
            "max ( , b )",
        ]
    );
    // each token has its own text: the text of the file is that of its tokens
    let text: String = tokens.iter().map(|(_, text)| text.as_str()).collect();
    assert!(text.contains("max(a,b);") && text.contains("max();"), "{text}");
}

/// The blanks and comments behind the call of a macro, and behind an argument in the text of a
/// macro, stay in the text. Without them the text of the syntax tree does not read as its
/// tokens: `` `T `N; `` was `realx;` and `nam=def from[lwr:upr]` of a parameter macro was
/// `g=1.0from[0.0:10.0]`. The tokens were right all the same; a file with an instantiation is
/// compiled from that text, read once more, and failed.
#[test]
fn blanks_behind_macros_are_kept() {
    let (tokens, messages, _) = expanded_tokens(
        "`define T real\n\
         `define N x\n\
         `define TWO 2.0\n\
         `define MPRcc(nam,def,lwr,upr) parameter real nam=def from[lwr:upr];\n\
         `define DECL(t, n) t n;\n\
         `define BOTH `T `N;\n\
         `define LAST(t) t `N\n\
         `T `N;\n\
         `TWO (a, b);\n\
         `MPRcc(g,1.0,0.0,10.0)\n\
         `DECL(real,y)\n\
         `BOTH\n\
         `T /* a comment */ `N;\n\
         `MPRcc(h,`TWO,0.0,`TWO * 2)\n\
         `LAST(real) ;\n\
         `T\n\
         `N\n\
         ;\n\
         `MPRcc(k,`TWO /* two */,0.0,10.0)\n",
    );
    assert_eq!(messages, [] as [String; 0]);
    let text: String = tokens.iter().map(|(_, text)| text.as_str()).collect();
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    assert_eq!(
        lines,
        [
            "real x;",
            "2.0 (a, b);",
            "parameter real g=1.0 from[0.0:10.0];",
            "real y;",
            "real x;",
            "real /* a comment */ x;",
            "parameter real h=2.0 from[0.0:2.0 * 2];",
            "real x ;",
            "real",
            "x",
            ";",
            "parameter real k=2.0 /* two */ from[0.0:10.0];",
        ]
    );

    // the text reads as its tokens
    assert_eq!(read_again(&text), written(&tokens));
}

/// The tokens that `text` is read as, without blanks and comments
fn read_again(text: &str) -> Vec<(SyntaxKind, &str)> {
    let mut pos = 0;
    lexer::tokenize(text)
        .into_iter()
        .filter_map(|token| {
            let range = pos..pos + usize::from(token.len);
            pos = range.end;
            let (kind, _) = token.kind.to_syntax(&text[range.clone()]);
            kind.filter(|kind| !kind.is_trivia()).map(|kind| (kind, &text[range]))
        })
        .collect()
}

/// The tokens that left the preprocessor, without blanks and comments
fn written(tokens: &[(SyntaxKind, String)]) -> Vec<(SyntaxKind, &str)> {
    tokens
        .iter()
        .filter(|(kind, _)| !kind.is_trivia())
        .map(|(kind, text)| (*kind, text.as_str()))
        .collect()
}

/// The text that leaves the preprocessor reads as the tokens that leave it. A file with an
/// instantiation is read a second time from that text, and a tool that prints the text
/// (`--expand`) hands it to another compiler.
///
/// Two tokens that no blank separates in the result, and that do not stand side by side in
/// one text, are kept apart by a blank that the preprocessor makes where the two would
/// read as something else: the texts of two macros (`` `T`N ``), a token in front of a
/// macro (`` x`N ``), what is left of a call that has no text (`` 1`NONE(q)2 ``), a comment
/// to the end of the line that ends the text of a macro.
///
/// Before, such a text read as other tokens: `12` for `1` and `2`, `<=` for `<` and `=`,
/// a comment for `/` and `/`.
#[test]
fn tokens_that_touch_are_kept_apart() {
    let defines = "`define T 1\n\
                   `define N 2\n\
                   `define DOT .\n\
                   `define STAR *\n\
                   `define SLASH /\n\
                   `define OPEN (\n\
                   `define NAME abc\n\
                   `define ESC \\esc+\n\
                   `define NONE(x)\n\
                   `define ID(x) x\n\
                   `define TWICE(x) x`ID(x)\n\
                   `define NEG(x) -x\n\
                   `define COMMENT 1 // to the end of the line\n\
                   `define BLOCK 1 /* a comment */\n\
                   `define LINES(x) x // the first \\\n + 2 * x // the second \\\n + 3 // the third\n";
    let cases = [
        // the texts of two macros
        "`T`N",
        "`NAME`NAME",
        "`NAME`T",
        "`T`DOT`N",
        "`T`DOT",
        "`DOT`N",
        "`SLASH`SLASH x",
        "`SLASH`STAR x",
        "`STAR`SLASH",
        "`STAR`STAR",
        "`OPEN`STAR x",
        "`STAR)",
        // a token of the file and the text of a macro
        "x`N",
        "1`NAME",
        "1.`N",
        "`T.5",
        "`T e3",
        "`T(`N)",
        "$abs`NAME",
        // a call that has no text
        "1`NONE(q)2",
        "a`NONE(q)b",
        "<`NONE(q)=",
        "1`NONE(q) 2",
        // arguments
        "`ID(a)`ID(b)",
        "`ID(<)`ID(=)",
        "`ID(<)`ID(<)`ID(<)",
        "`ID(/)`ID(/) x",
        "`ID(&)`ID(&)",
        "`ID(|)`ID(|)",
        "`ID(=)`ID(=)",
        "`ID(!)`ID(=)",
        "`ID(-)`ID(>)",
        "`TWICE(a)",
        "`TWICE(1)",
        "`NEG(-1)",
        "`NEG(>)",
        // an escaped identifier ends at a blank
        "`ESC+1",
        "`ESC`T",
        "`ESC;",
        // a comment
        "`COMMENT+2;",
        "`COMMENT`N",
        "`COMMENT\n+2;",
        "`BLOCK+2;",
        "`BLOCK`N",
        "`COMMENT // and one of the file\n+2;",
        "`COMMENT /* and one of the file */ +2;",
        "`SLASH// a comment of the file",
        "`SLASH/* a comment of the file */ x",
        "`ESC/* a comment of the file */ x",
        "`T/* a comment of the file */`N",
        // a macro of several lines with a comment on each
        "`LINES(a)*b;",
        "`LINES(`T)`N;",
        "`LINES(`COMMENT)`COMMENT;",
        // texts that the preprocessor makes
        "`__LINE__`__LINE__",
        "`__LINE__`T",
        "x`__LINE__",
        "`__FILE__`__FILE__",
        "`__FILE__`NAME",
        "`__LINE__.5",
        // what stands side by side in one text is left as it is
        "a+b*(c-1.5e3)<=d",
        "`T+`N",
        "(`T)(`N)",
        "`ID(a+b)*`ID(c)",
    ];
    let mut failed = Vec::new();
    for case in cases {
        let (tokens, messages, _) = expanded_tokens(&format!("{defines}{case}\n"));
        assert_eq!(messages, [] as [String; 0], "{case}");
        let text: String = tokens.iter().map(|(_, text)| text.as_str()).collect();
        if read_again(&text) != written(&tokens) {
            failed.push(format!("{case} is {:?}", text.trim()));
        }
    }
    assert_eq!(failed, [] as [String; 0], "{} of {} cases", failed.len(), cases.len());

    // no blank is made where none is needed
    for (case, expected) in [
        ("a+b*(c-1.5e3)<=d", "a+b*(c-1.5e3)<=d"),
        ("`T+`N", "1+2"),
        ("(`T)(`N)", "(1)(2)"),
        ("`ID(a+b)*`ID(c);", "a+b*c;"),
        ("`T`N", "1 2"),
        ("x`N", "x 2"),
        ("`ID(<)`ID(=)", "< ="),
        ("`COMMENT+2;", "1 // to the end of the line\n+2;"),
        ("`COMMENT +2;", "1 // to the end of the line\n +2;"),
        ("`COMMENT\n+2;", "1 // to the end of the line\n+2;"),
        ("`BLOCK+2;", "1 /* a comment */+2;"),
    ] {
        let (text, _, _) = expanded(&format!("{defines}{case}\n"));
        assert_eq!(text.trim(), expected, "{case}");
    }

    // a text that ends in a comment to the end of the line, without a newline: the lexer
    // did not come back from it
    for src in ["x // the end", "//", "`define LAST 1 // the end", "`T // the end", "`COMMENT"] {
        let (tokens, messages, _) = expanded_tokens(&format!("{defines}{src}"));
        assert_eq!(messages, [] as [String; 0], "{src}");
        let text: String = tokens.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(read_again(&text), written(&tokens), "{src}");
    }

    // a directive counts the blanks that were made in front of it: the place of
    // `default_transition is a place in the text
    let (text, messages, res) = expanded(&format!(
        "{defines}module none; real x = `T`N + `COMMENT*2 + `T`N; endmodule\n\
         `default_transition 5n\n\
         module first; real x = `T`N + `COMMENT*2; endmodule `default_transition 7n\n\
         module second; endmodule\n"
    ));
    assert_eq!(messages, [] as [String; 0]);
    let first = text.find("module first;").unwrap() as u32;
    let second = text.find("module second;").unwrap() as u32;
    // a directive leaves nothing of its line: its place is that of the module behind it
    assert_eq!(&text[first as usize - 10..first as usize], "endmodule\n");
    assert_eq!(res.default_transition((first - 1).into()), None);
    assert_eq!(res.default_transition(first.into()), Some(5.0 * 1e-9));
    assert_eq!(&text[second as usize - 10..second as usize], "endmodule ");
    assert_eq!(res.default_transition((second - 1).into()), Some(5.0 * 1e-9));
    assert_eq!(res.default_transition(second.into()), Some(7.0 * 1e-9));
}

/// The statements of the text that leaves the preprocessor for `src`: the texts of the tokens
/// of each, with one blank between two. The source has no message.
fn statements(src: &str) -> Vec<String> {
    let (tokens, messages, _) = expanded_tokens(src);
    assert_eq!(messages, [] as [String; 0], "{src}");
    let texts: Vec<&str> = tokens
        .iter()
        .filter(|(kind, _)| !kind.is_trivia())
        .map(|(_, text)| text.as_str())
        .collect();
    texts
        .split(|text| *text == ";")
        .filter(|statement| !statement.is_empty())
        .map(|statement| statement.join(" "))
        .collect()
}

/// `` `__FILE__ `` and `` `__LINE__ `` (Verilog-AMS 2023, 10.7): "`__FILE__ expands to the name
/// of the current input file, in the form of a string literal. This is the path by which a
/// tool opened the file, not the short name specified in `include or as a tool's input file
/// name argument." "`__LINE__ expands to the current input line number, in the form of a
/// simple decimal number."
///
/// Before, each was "macro '`__FILE__' has not been declared".
#[test]
fn file_and_line() {
    let (tokens, messages, _) = expanded_tokens("`__FILE__\n\n  `__LINE__ `__LINE__\n");
    assert_eq!(messages, [] as [String; 0]);
    let tokens: Vec<_> = tokens.into_iter().filter(|(kind, _)| !kind.is_trivia()).collect();
    assert_eq!(
        tokens,
        [
            (SyntaxKind::STR_LIT, "\"/default_transition.va\"".to_owned()),
            (SyntaxKind::INT_NUMBER, "3".to_owned()),
            (SyntaxKind::INT_NUMBER, "3".to_owned()),
        ]
    );

    // the line of the call, whatever stands in front of it: comments of several lines, a
    // line that goes on behind a backslash, directives, a condition that does not hold
    assert_eq!(
        statements(
            "/* 1\n 2\n 3 */ `__LINE__;\n\
             `define TWO 1 + \\\n 1\n\
             `__LINE__;\n\
             `ifdef NOT_DEFINED\n`__LINE__;\n`else\n`__LINE__;\n`endif\n\
             `timescale 1ns / 1ps\n\
             a = `__LINE__ + `TWO; b = `__LINE__\n;\n\
             \"a string\n`__LINE__\";\r\n`__LINE__;\n"
        ),
        ["3", "6", "10", "a = 13 + 1 + 1", "b = 13", "\"a string\n`__LINE__\"", "17"]
    );

    // "An `include directive changes the expansions of `__FILE__ and `__LINE__ to
    // correspond to the included file. At the end of that file, when processing resumes on
    // the input file that contained the `include directive, the expansions of `__FILE__ and
    // `__LINE__ revert to the values they had before the `include (but `__LINE__ is then
    // incremented by one as processing moves to the line after the `include)."
    assert_eq!(
        statements("`__LINE__;\n`include \"outer.vams\"\n`__FILE__ `__LINE__;\n"),
        [
            "1",
            // outer.vams, its first line; then place.vams, which it includes there
            "1 \"/dir/place.vams\" 3",
            "5",
            "\"/outer.vams\" 2",
            "\"/default_transition.va\" 3",
        ]
    );

    // In the text of a macro: the line where the macro is called in the file that is read.
    // The text of a macro is no input: the file and the line are not those of its `define.
    assert_eq!(
        statements(
            "`define HERE `__LINE__\n\
             `define AT(x) x: `__FILE__ `HERE\n\
             `include \"dir/place.vams\"\n\
             \n\
             `HERE;\n\
             `AT(a);\n\
             `AT(\n`__LINE__\n);\n\
             `THERE;\n"
        ),
        [
            "\"/dir/place.vams\" 3",
            "5",
            "5",
            "a : \"/default_transition.va\" 6",
            // an argument is read where it stands, the text of the macro where it is called
            "8 : \"/default_transition.va\" 7",
            "\"/default_transition.va\" , 10",
        ]
    );

    // "A `line directive (as defined in IEEE Std 1364 Verilog) changes `__LINE__ and may
    // change `__FILE__ as well.": the line that follows the directive has its number, and
    // the file its name. An included file is its own, and the directive holds again behind it.
    assert_eq!(
        statements(
            "`__LINE__;\n\
             `line 100 \"made/from.va\" 1\n\
             `__FILE__ `__LINE__;\n\
             \n\
             `__LINE__;\n\
             `include \"dir/place.vams\"\n\
             `__FILE__ `__LINE__;\n\
             `line 7 \"other.va\" 2 // back\n\
             `__FILE__ `__LINE__;\n"
        ),
        [
            "1",
            "\"made/from.va\" 100",
            "102",
            "\"/dir/place.vams\" 3",
            "5",
            "\"made/from.va\" 104",
            "\"other.va\" 7",
        ]
    );

    // `ifdef finds them; neither is the name of a macro that `undef could take away
    assert_eq!(
        statements(
            "`ifdef __FILE__\n`ifdef __LINE__\n`__LINE__;\n`endif\n`endif\n\
             `ifndef __FILE__\nnot_there;\n`endif\n"
        ),
        ["3"]
    );
    let (tokens, messages, _) = expanded_tokens("`undef __LINE__\n`__LINE__\n");
    assert_eq!(messages, ["cannot undefine macro '`__LINE__'"]);
    assert_eq!(tokens.iter().filter(|(kind, _)| !kind.is_trivia()).count(), 1);
    // neither has an argument: a list behind the call is none of it
    assert_eq!(statements("f(`__LINE__, `__LINE__(a, b));\n"), ["f ( 1 , 1 ( a , b ) )"]);
}

/// `` `default_transition `` (Verilog-AMS 2023, 10.3): "the default rise and fall times for a
/// transition filter are derived from the transition_time value of the directive which
/// immediately precedes the transition filter". The directive leaves nothing in the text;
/// its time is kept with its place, and a place in the text has the time of the directive
/// in front of it.
#[test]
fn default_transition() {
    let (text, messages, res) = expanded(
        "module none; endmodule\n\
         `default_transition 10n\n\
         module first; endmodule // a comment\n\
         module second; endmodule\n\
         `define HALF 1.5e-9\n\
         `default_transition 2 * `HALF   // of the macro\n\
         module third; endmodule\n\
         `default_transition 0\n\
         module fourth; endmodule\n",
    );
    assert_eq!(messages, [] as [String; 0]);
    assert!(
        !text.contains("default_transition") && !text.contains("10n") && !text.contains("1.5e-9")
    );
    let time = |module: &str| {
        let offset = text.find(&format!("module {module};")).unwrap() as u32;
        res.default_transition(offset.into())
    };
    assert_eq!(time("none"), None);
    // as the literal of an analog block: 10 times 1e-9
    assert_eq!(time("first"), Some(10.0 * 1e-9));
    assert_eq!(time("second"), Some(10.0 * 1e-9));
    assert_eq!(time("third"), Some(2.0 * 1.5e-9));
    assert_eq!(time("fourth"), Some(0.0));
    assert_eq!(res.default_transition(0.into()), None);
    assert_eq!(res.default_transition((text.len() as u32).into()), Some(0.0));

    // "The scope of this directive is similar to the scope of the `define compiler
    // directive": a directive of an included file holds behind the `include, as the macro
    // of that file does. `resetall sets the compiler directives back to their defaults
    // (IEEE Std 1364): no time.
    let (text, messages, res) = expanded(
        "module none; endmodule\n\
         `resetall\n\
         module still_none; endmodule\n\
         `include \"times.vams\"\n\
         module included; endmodule\n\
         `resetall\n\
         module reset; endmodule\n\
         `default_transition `HEADER_TIME\n\
         module again; endmodule\n",
    );
    assert_eq!(messages, [] as [String; 0]);
    let time = |module: &str| {
        let offset = text.find(&format!("module {module};")).unwrap() as u32;
        res.default_transition(offset.into())
    };
    assert_eq!(time("none"), None);
    assert_eq!(time("still_none"), None);
    assert_eq!(time("included"), Some(4.0 * 1e-9));
    assert_eq!(time("reset"), Some(0.0));
    assert_eq!(time("again"), Some(6.0 * 1e-9));

    // the forms of the time: "transition_time ::= constant_expression", a real value
    for (arg, expected) in [
        ("1n", 1e-9),
        ("1", 1.0),
        ("2.5e-9", 2.5e-9),
        ("0.5u", 0.5 * 1e-6),
        ("3p", 3.0 * 1e-12),
        ("1_000f", 1000.0 * 1e-15),
        ("1.0", 1.0),
        ("+2n", 2.0 * 1e-9),
        ("3 * 2n", 3.0 * (2.0 * 1e-9)),
        ("(1n + 3n) / 4", (1e-9 + 3.0 * 1e-9) / 4.0),
        ("10n - 4n", 10.0 * 1e-9 - 4.0 * 1e-9),
        ("-(-1n)", 1e-9),
        ("0.0", 0.0),
        ("1n // the rise and fall time", 1e-9),
        ("/* of all */ 1n", 1e-9),
    ] {
        let (text, messages, res) = expanded(&format!("`default_transition {arg}\nmodule m;\n"));
        assert_eq!(messages, [] as [String; 0], "{arg}");
        assert_eq!(text.trim_start(), "module m;\n", "{arg}");
        assert_eq!(res.default_transition((text.len() as u32).into()), Some(expected), "{arg}");
    }

    // a macro of the command line and a macro with an argument
    let (_, messages, res) = expanded(
        "`define TIMES(x, n) (x * n)\n`define T 2n\n`default_transition `TIMES(`T, 4)\nmodule m;\n",
    );
    assert_eq!(messages, [] as [String; 0]);
    assert_eq!(res.default_transition(1000.into()), Some(2.0 * 1e-9 * 4.0));

    // what is no time: negative, no number, not a constant expression of numbers
    let invalid = "invalid arguments of `default_transition: expected a transition time that is not negative, as in `default_transition 1n";
    for arg in
        ["-1n", "1n -", "tr", "1n 2n", "\"1n\"", "1n;", "(1n", "1 / 0", "0 / 0", "$abstime", "1n +"]
    {
        let (text, messages, res) = expanded(&format!("first\n`default_transition {arg}\nlast\n"));
        assert_eq!(messages, [invalid], "{arg}");
        // the line is read to its end and leaves nothing
        assert_eq!(text, "first\nlast\n", "{arg}");
        assert_eq!(res.default_transition(1000.into()), None, "{arg}");
    }

    // "it can be used only outside of module definitions"
    let (_, messages, res) =
        expanded("`default_transition 1n\nmodule m;\n`default_transition 2n\nendmodule\nmodule n;\nendmodule\n`default_transition 3n\n");
    assert_eq!(
        messages,
        ["the compiler directive `default_transition can be used only outside of module definitions"]
    );
    // the directive inside of the module holds for nothing
    assert_eq!(res.default_transitions.len(), 2);
    assert_eq!(res.default_transition(1000.into()), Some(3.0 * 1e-9));

    // behind a condition, and in an included file
    let (_, messages, res) = expanded(
        "`ifdef NOT_DEFINED `default_transition 1n `else `default_transition 2n `endif\nmodule m;\n",
    );
    assert_eq!(messages, [] as [String; 0]);
    assert_eq!(res.default_transition(1000.into()), Some(2.0 * 1e-9));
}

/// The text of a macro is not read for directives. `ifdef, `else, `elsif, `endif, `include,
/// `undef and `resetall are an error where the macro is defined, once for each.
///
/// Before, the compiler did not come back from such a line: it filled the memory with
/// copies of the message "encountered unexpected token!" until the system stopped it.
#[test]
fn directive_in_macro() {
    assert_eq!(
        diagnostics(
            "`define FIN `endif\n`define COND `ifdef FIN a `else b `endif\n`define INC(x) x `include \"constants.vams\" x\n`define UN `undef FIN\n`define ALT `elsif FIN\nlast\n"
        ),
        [
            "the compiler directive `endif is not supported in the text or an argument of a macro",
            "the compiler directive `ifdef is not supported in the text or an argument of a macro",
            "the compiler directive `else is not supported in the text or an argument of a macro",
            "the compiler directive `endif is not supported in the text or an argument of a macro",
            "the compiler directive `include is not supported in the text or an argument of a macro",
            "the compiler directive `undef is not supported in the text or an argument of a macro",
            "the compiler directive `elsif is not supported in the text or an argument of a macro",
        ]
    );
    // in an argument of the call of a macro as well
    assert_eq!(
        diagnostics("`define ID(x) x\n`define USE `ID(`endif)\nlast\n"),
        ["the compiler directive `endif is not supported in the text or an argument of a macro"]
    );

    // `resetall: a message for each one in a text, and what else the text has is the macro
    let resetall =
        "the compiler directive `resetall is not supported in the text or an argument of a macro";
    assert_eq!(diagnostics("`define RST `resetall\n`RST\nlast\n"), [resetall]);
    let (text, messages, _) = expanded("`define TWO a `resetall b `resetall c\n`TWO\nlast\n");
    assert_eq!(messages, [resetall, resetall]);
    assert_eq!(text.split_whitespace().collect::<Vec<_>>(), ["a", "b", "c", "last"]);
    // where the macro is called, the time of a `default_transition is not set back
    let (_, messages, res) =
        expanded("`default_transition 1n\n`define RST `resetall\n`RST\nmodule m;\n");
    assert_eq!(messages, [resetall]);
    assert_eq!(res.default_transition(1000.into()), Some(1e-9));

    // A directive that is read and has no effect has none in the text of a macro either
    // (ignored_directives has what is left of such a macro: nothing). Its arguments may be
    // those of the macro.
    assert_eq!(
        diagnostics("`define TS(unit) `timescale unit/1ps\n`TS(1ns)\nlast\n"),
        [] as [String; 0]
    );
    // each of them
    for directive in [
        "`timescale 1ns / 1ps",
        "`celldefine",
        "`endcelldefine",
        "`default_nettype none",
        "`default_discipline electrical",
        "`unconnected_drive pull1",
        "`nounconnected_drive",
        "`pragma protect",
        "`line 3 \"file.va\" 1",
        "`begin_keywords \"VAMS-2023\"",
        "`end_keywords",
    ] {
        let (text, messages, _) = expanded(&format!("`define M {directive}\n`M\nlast\n"));
        assert_eq!(messages, [] as [String; 0], "{directive}");
        assert_eq!(text.trim(), "last", "{directive}");
    }
    // `default_transition changes the modules that follow it: it is not dropped
    assert_eq!(
        diagnostics("`define DT `default_transition 1n\nlast\n"),
        ["the compiler directive `default_transition is not supported in the text or an argument of a macro"]
    );
}

/// The arguments of a call that stands in no text of a macro are not read for directives
/// either: the message names the argument beside the text.
#[test]
fn directive_in_macro_argument() {
    assert_eq!(
        diagnostics("`define ID(x) x\n`ID(`endif)\nlast\n"),
        ["the compiler directive `endif is not supported in the text or an argument of a macro"]
    );
    // `resetall as well: in a call in the file, and in a call in the text of a macro
    let resetall =
        "the compiler directive `resetall is not supported in the text or an argument of a macro";
    assert_eq!(
        diagnostics("`define ID(x) x\n`ID(`resetall)\n`define USE `ID(`resetall)\nlast\n"),
        [resetall, resetall]
    );
}

/// A macro whose text calls the macro again, itself or by way of other macros, is an error
/// where it is used, and the call gives no text.
#[test]
fn macro_recursion() {
    assert_eq!(
        diagnostics("`define A x `A y\nfirst `A last\n"),
        ["macro '`A' was called recursively"]
    );
    assert_eq!(
        diagnostics("`define A (`B)\n`define B (`C + 1)\n`define C `A\nfirst `B last\n"),
        ["macro '`B' was called recursively"]
    );
    // in an argument of a call in its own text
    assert_eq!(
        diagnostics("`define ID(x) x\n`define F(x) `ID(`F(x))\n`F(1)\n"),
        ["macro '`F' was called recursively"]
    );
    // defined, and not used
    assert_eq!(diagnostics("`define A `A\nlast\n"), [] as [String; 0]);

    // no recursion: a macro in an argument of its own call, and a macro that the text of
    // another calls twice
    assert_eq!(
        diagnostics(
            "`define MAX(a,b) ((a) > (b) ? (a) : (b))\n`MAX(`MAX(1, 2), `MAX(3, `MAX(4, 5)))\n"
        ),
        [] as [String; 0]
    );
    assert_eq!(
        diagnostics(
            "`define ONE 1\n`define TWO (`ONE + `ONE)\n`define FOUR (`TWO + `TWO)\n`FOUR `FOUR\n"
        ),
        [] as [String; 0]
    );
}

/// Files that include one another are read 100 deep. A file that includes itself reaches
/// the limit.
#[test]
fn include_depth() {
    let sources = TestSourceProvider::new(vec![]);
    let file = sources
        .vfs
        .borrow_mut()
        .add_virt_file("/self.va", "first\n`include \"self.va\"\nlast\n".to_owned().into());
    let Preprocess { ts, diagnostics, .. } = preprocess(&sources, file);
    let messages: Vec<String> =
        diagnostics.iter().map(|diagnostic| diagnostic.to_string()).collect();
    assert_eq!(messages, ["files are included more than 100 deep"]);
    // the file itself and 100 times as an included file: "first" and "last" of each
    let identifiers = ts.iter().filter(|token| format!("{:?}", token.kind) == "IDENT").count();
    assert_eq!(identifiers, 202);
}

/// A file that includes itself twice ends with one error. Without the stop at the first include
/// that is too deep, the number of includes doubles at every level and this test does not end.
#[test]
fn include_self_twice() {
    let include = "`include \"macro_expansion_test.va\"\n";
    assert_eq!(diagnostics(&include.repeat(2)), ["files are included more than 100 deep"]);
}

/// The name of a compiler directive cannot be the name of a macro: with `` `define line(x) x ``,
/// `` `line(1) `` would be the directive and not the macro.
#[test]
fn macro_named_like_directive() {
    let directives = [
        "define",
        "undef",
        "include",
        "ifdef",
        "ifndef",
        "else",
        "elsif",
        "endif",
        "resetall",
        "timescale",
        "celldefine",
        "endcelldefine",
        "default_nettype",
        "default_discipline",
        "default_transition",
        "unconnected_drive",
        "nounconnected_drive",
        "pragma",
        "line",
        "begin_keywords",
        "end_keywords",
        "__FILE__",
        "__LINE__",
    ];
    for name in directives {
        assert_eq!(
            diagnostics(&format!("`define {name} 1\nlast\n")),
            [format!("`{name} is a compiler directive: it cannot be the name of a macro")],
            "{name}"
        );
    }
    // with arguments as well, and the macro is not defined then
    assert_eq!(
        diagnostics("`define line(x) x\n`ifdef line\n`undefined_macro\n`endif\n"),
        ["`line is a compiler directive: it cannot be the name of a macro"]
    );
    // other names
    assert_eq!(
        diagnostics(
            "`define LINE 1\n`define timescales 2\n`define __FILE \"f\"\n`LINE `timescales `__FILE\n"
        ),
        [] as [String; 0]
    );
}

/// "The `undef compiler directive shall have no effect on predefined Verilog-AMS macros"
/// (Verilog-AMS 2023, 10.4): those whose name begins with `__VAMS_`.
#[test]
fn undef_of_predefined_macro() {
    const SRC: &str = r#"
`undef __VAMS_ENABLE__
`undef __VAMS_COMPACT_MODELING__
`undef OTHER
`ifdef __VAMS_ENABLE__
enabled
`endif
`ifdef __VAMS_COMPACT_MODELING__
compact
`endif
`ifdef OTHER
other
`endif
"#;
    let sources = TestSourceProvider::new(vec![]).with_macro_flags(&[
        "__VAMS_ENABLE__",
        "__VAMS_COMPACT_MODELING__",
        "OTHER",
    ]);
    let file =
        sources.vfs.borrow_mut().add_virt_file("/macro_expansion_test.va", SRC.to_owned().into());
    check_prepocessor(sources, file, "undef_of_predefined_macro")
}
