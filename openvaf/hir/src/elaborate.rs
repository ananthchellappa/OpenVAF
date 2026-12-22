//! Module-instantiation elaboration: a text-level "flattening" pass that
//! turns `resistor #(.r(1e3)) r1(in, out);`-style instantiation statements
//! into an ordinary, hand-written-looking flat module, by textually
//! inlining the referenced module's own declarations (alpha-renamed with a
//! per-instance prefix, with ports/parameters bound to the instantiation's
//! actual arguments) in place of the instantiation statement.
//!
//! This runs once, eagerly, right after a [`CompilationDB`] is constructed
//! (see [`elaborate_instantiations`]), entirely as ordinary Rust code
//! operating on the already-working `db`/`root_file` -- it does not hook
//! into the salsa `parse`/`preprocess` query chain. If elaboration produces
//! new text, it is registered as a new virtual file in the database's
//! `Vfs` and `db.root_file` is redirected to it; every downstream stage
//! (`hir_def`, `hir_ty`, `hir_lower`, `mir*`, `sim_back`, `osdi`) then sees
//! what looks like an ordinary flat file and requires zero changes.
//!
//! No span provenance is tracked from the flattened text to the file (unlike
//! the `` `include``/macro-expansion machinery in `preprocessor::sourcemap`,
//! which this pass deliberately does not hook into -- see `Enhancement-5.md`
//! for the rationale). A file with an error is therefore not flattened, so
//! that its diagnostics are those of the file as it was written, and what is
//! wrong with a port connection is said here, at the connection.
//!
//! Known limitation: an error that only the flattened text has still points
//! at the synthesized flattened file.
//!
//! The items of an instance are items of the module that has it in the flattened text,
//! each with the names of the instances in front of its own (`x1__mid`, `x1__y_0__g`):
//! its nets, variables, parameters, branches, functions and named blocks ("each module
//! instance and named begin-end block define a new branch of the hierarchy", Verilog-AMS
//! 2023, 6.7). Two items can get one name that way, which the file as it was written
//! does not have as an error: it is refused at the instantiation, with both items (see
//! [`ElabCtx::claim`]). The name of an attribute is no name of the module, and stays.
//!
//! A port of a discipline with a flow that is connected to a net of a
//! discipline without one (`voltage v1; leaf x1(a, v1);` with `electrical`
//! ports) is a net of the instance, of the discipline of the port, and a
//! potential of zero ties it to the net: the two are one node, and the flows
//! of the instantiated module are written on a net that can have them (see
//! [`ElabCtx::check_disciplines`]).
//!
//! A name of a port connection that the module does not declare is a net of
//! the module ("Nets can be used in structural descriptions without being
//! declared", Verilog-AMS 2023, 3.6.5), of the discipline of the ports that it
//! is connected to (7.4.1): its declaration is written into the flattened
//! text. The lint `undeclared_net` names such nets in the file as it was
//! written. A net and a port of disciplines that are not compatible are
//! refused at the connection (7.4.3).
//!
//! Bus port actuals may be whole buses, constant part-selects or concatenations
//! ("a vector net formed as a result of the concatenation operator", Verilog-AMS
//! 2023, 6.5.5). Bindings are built in declaration order, retaining the direction
//! of both ranges; the leftmost net of a concatenation is the leftmost bit of the
//! port. "The sizes of the ports and net need to match" (6.5.7.1): a net, a bus, a
//! slice and a concatenation are width/bounds checked, none is broadcast as text,
//! and what cannot be connected is said at the place of the connection in the file.
//! At the scalar port of an array of instances a bus has one bit for each instance.
//!
//! A bus *port* needs a different substitution mechanism than everything
//! else in this pass: an ordinary rename (`p` -> `prefix__p`) is a single
//! whole-token substitution, but a bus port's bit 0 and bit 1 need to
//! become *different* identities (e.g. `a[0]`/`a[1]`), and the source text
//! only ever contains the bare base identifier (`p`) with the bit-select
//! (`[0]`) as separate tokens right after it -- there is no single token
//! to look up a per-bit answer under. `find_bus_port_holes` handles this
//! by scanning for `ident '[' index ']'` token sequences matching a
//! bus port's base name and replacing the *whole* sequence, turning it
//! into an ordinary hole for `render_with_holes`.
//!
//! The index of such a bit-select is an integer literal, or it has its
//! value only later, where the body is lowered: a genvar in an analog
//! for-loop (`p[i+1]`), a constant expression (``p[`W-1]``). A literal
//! names the net the bit is bound to. Any other index stays an index, of
//! the bus that the port is connected to (see [`ByIndex`]).
//!
//! A vector branch of the module of an instance (`branch (a, b) br;` with a bus as a
//! terminal, Verilog-AMS 2023, 3.12) is a vector branch of the module that has the
//! instance, with the name of the instance in front of its own (`x1__br`, and its
//! elements `x1__br[1]`). A terminal that is a bus port is the part of the bus that its
//! nets are, or the port is a bus of the instance whose bits are tied to their nets (see
//! [`vector_terminals`]). The branch of a bus port (`branch (<a>) pa;`, 3.12.1) is not
//! declared there: the flow of an element of it is the flow into a bit of the port of the
//! instance (see [`port_element_flows`]), also where a path reads it from a module around
//! the instance (`I(x1.pa[1])`, see [`ElabCtx::note_path_elements`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use basedb::diagnostics::sink::Buffer;
use basedb::diagnostics::{
    ConsoleSink, Diagnostic, DiagnosticSink, Label, LabelStyle, Report, Severity,
};
use basedb::lints::{self, Lint, LintSrc};
use basedb::{AstId, AstIdMap, BaseDB, FileId, VfsStorage};
use hir_def::db::HirDefDB;
use hir_def::item_tree::{
    bus_bit_name, not_one_index, BlockScopeItem, BusDecl, BusPart, FunctionItem, ItemTree,
    Module as TreeModule, ModuleItem, Node,
};
use hir_def::{genvar_expr, DisciplineId, ItemTreeId, NatureId};
use hir_ty::db::HirTyDB;
use hir_ty::lower::NatureKey;
use hir_ty::DisciplineTy;
use syntax::ast::ArgListOwner;
use syntax::name::{kw, AsName, Name};
use syntax::sourcemap::SourceMap;
use syntax::{ast, AstNode, ConstExprValue, Parse, SourceFile, SyntaxKind, TextRange, TextSize};
use tokens::lexer::{LiteralKind, TokenKind};

use crate::db::CompilationDB;

/// What is wrong with the instantiations of a file, as it is printed: found while the
/// instances are flattened, and an error of the source as a diagnostic of it is. The error
/// of [`CompilationDB::new`] holds it, so that a caller can tell it from an error of
/// another kind: a file that cannot be read, for example.
#[derive(Debug)]
pub struct InstantiationError(String);

impl std::fmt::Display for InstantiationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InstantiationError {}

/// What the flattened file does not say of its text and `%m` prints ("the hierarchical
/// name of the module, task, function, or named block which invokes the system task",
/// Verilog-AMS 2023, 9.4.4): the items of an instance are items of the module there, under
/// other names. The places are those of the flattened file. It is kept beside the file:
/// the text is what it was, and no place of it moves.
#[derive(Debug, Default)]
pub(crate) struct Hierarchy {
    /// Where the text of an instance begins and where it ends, in the order of the file:
    /// the place, and the instance whose text follows, as the names of the instances from
    /// the module down to it with periods between them (`y1.x1`, `z[0]`). Empty for the
    /// text of the module itself.
    instances: Vec<(TextSize, String)>,
    /// The named blocks and the analog functions that are written with another name than
    /// their own (`x1__blk`): by the place of that name, the name in the source
    names: HashMap<TextSize, String>,
}

impl Hierarchy {
    /// The file is not flattened, or none of its modules has an instance
    pub(crate) fn is_empty(&self) -> bool {
        self.instances.is_empty() && self.names.is_empty()
    }

    /// The instance whose text has the place `at`: empty for the text of a module itself
    pub(crate) fn instance(&self, at: TextSize) -> &str {
        let behind = self.instances.partition_point(|(start, _)| *start <= at);
        behind.checked_sub(1).map_or("", |last| &self.instances[last].1)
    }

    /// The name in the source of the block or function whose name is written at `at`, if
    /// it is written with another one
    pub(crate) fn name(&self, at: TextSize) -> Option<&str> {
        self.names.get(&at).map(String::as_str)
    }
}

/// Takes the marks of the levels (see [`ElabCtx::level_mark`]) out of `text`, the text of
/// the flattened file: the text without them, and what they say of its places.
fn take_levels(text: &str, mark: char, levels: &[String]) -> (String, Hierarchy) {
    let mut out = String::with_capacity(text.len());
    let mut hierarchy = Hierarchy::default();
    // the instances whose text is being read, from the module down
    let mut open: Vec<&String> = Vec::new();
    let mut pieces = text.split(mark);
    out.push_str(pieces.next().unwrap_or_default());
    while let (Some(said), Some(behind)) = (pieces.next(), pieces.next()) {
        let at = TextSize::of(out.as_str());
        let (kind, number) = said.split_at(said.len().min(1));
        let level = number.parse().ok().and_then(|number: usize| levels.get(number));
        match (kind, level) {
            ("<", Some(path)) => {
                open.push(path);
                hierarchy.instances.push((at, path.clone()));
            }
            (">", None) => {
                open.pop();
                let around = open.last().map_or_else(String::new, |path| (*path).clone());
                hierarchy.instances.push((at, around));
            }
            ("=", Some(name)) => {
                hierarchy.names.insert(at, name.clone());
            }
            _ => unreachable!("a mark of the levels says {said:?}"),
        }
        out.push_str(behind);
    }
    (out, hierarchy)
}

/// Counts the errors among the diagnostics of a file, and prints nothing
struct ErrorCount(usize);

impl DiagnosticSink for ErrorCount {
    fn add_report(&mut self, report: Report) {
        if report.severity == Severity::Error {
            self.0 += 1
        }
    }
}

/// Entry point, called from [`CompilationDB::new`], and once more when an option changes
/// that decides what is an error ([`CompilationDB::set_full_semantics_flag`]). No-op (and
/// cheap: one `item_tree` lookup) for the overwhelming majority of files, which contain no
/// instantiations at all.
///
/// It starts from the file as it was written every time, and makes that file the root
/// file again if it is not flattened.
pub(crate) fn elaborate_instantiations(db: &mut CompilationDB) -> anyhow::Result<()> {
    let root_file = db.source_file();
    db.set_root_file(root_file);
    db.set_hierarchy(Hierarchy::default());
    let tree = db.item_tree(root_file);

    let has_any_instantiation = tree
        .data
        .modules
        .iter()
        .any(|m| m.items.iter().any(|it| matches!(it, ModuleItem::Instantiation(_))));
    if !has_any_instantiation {
        return Ok(());
    }

    // A file with an error is not flattened: it stays the root file, so that the normal
    // diagnostic path reports what is wrong with it against the text that was written.
    //
    // The flattened text is made of the syntax tree of the file and has no instantiation.
    // What is wrong with an instantiation is therefore not in it, and the file would
    // compile without a word: a cycle, a module that is not there, a parameter or a port
    // that the instantiated module does not have, one connection too many, and what the
    // parser did not understand of it (`leaf x1(a, b` without its parenthesis). Every
    // other error would be reported against the flattened text, at a place that is none
    // of the file, and once more for each instance of the module that has it.
    let mut errors = ErrorCount(0);
    crate::diagnostics::collect(db, root_file, &mut errors);
    if errors.0 != 0 {
        return Ok(());
    }

    let ast_id_map = db.ast_id_map(root_file);
    let parse = db.parse(root_file);
    let by_name: HashMap<Name, ItemTreeId<TreeModule>> =
        tree.data.modules.iter_enumerated().map(|(id, m)| (m.name.clone(), id)).collect();

    // The flattened text is made of the syntax tree, and no compiler directive is part of
    // that: the `default_transition that a module follows is written in front of it again.
    let preprocess = db.preprocess(root_file);
    let transition_times = tree
        .data
        .modules
        .iter_enumerated()
        .map(|(id, module)| {
            let start = ast_id_map.get(module.ast_id).range().start();
            (id, preprocess.default_transition(start).filter(|time| *time > 0.0))
        })
        .collect();

    // "Nets can be used in structural descriptions without being declared." (3.6.5)
    let mut implicit = HashMap::new();
    for (id, module) in tree.data.modules.iter_enumerated() {
        let module_ast = ast_id_map.get(module.ast_id).to_node(parse.tree().syntax());
        let nets = implicit_nets(&tree, module, &module_ast);
        if !nets.is_empty() {
            implicit.insert(id, nets.into_keys().map(|name| (name, None)).collect());
        }
    }
    let incompatible = incompatible_disciplines(db, root_file, &tree);
    let natures = discipline_natures(db, root_file, &tree);
    // What this pass writes into the text and finds there again is no text of the file:
    // see [`ElabCtx::tag`] and [`ElabCtx::mark`]. A comment, a string and an escaped name
    // can have any character.
    let text = parse.tree().syntax().text().to_string();
    let is_name =
        |kind: TokenKind| matches!(kind, TokenKind::SimpleIdent | TokenKind::EscapedIdent);
    // the numbers that follow an `h` in a name of the file, and what each of them begins with
    let mut numbers = HashSet::new();
    for (start, end, _) in token_spans(&text).into_iter().filter(|span| is_name(span.2)) {
        for (h, _) in text[start..end].match_indices('h') {
            let digits = &text[start + h + 1..end];
            let len = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
            numbers.extend((1..=len).map(|len| &digits[..len]));
        }
    }
    let free = |tag: &String| !numbers.contains(&tag[1..]);
    let tag = (0u64..).map(|k| format!("h{k}")).find(free).unwrap_or_default();
    // none that this pass writes itself: a letter, a digit, a sign or white space
    let used: HashSet<char> = text.chars().collect();
    let free = |c: &char| !(c.is_ascii_graphic() || c.is_ascii_whitespace() || used.contains(c));
    let mut marks = ('\u{1}'..=char::MAX).filter(free);
    // the second one begins a piece of text that is written into the file: no white space
    let (Some(mark), Some(level_mark)) = (marks.next(), marks.find(|c| !c.is_whitespace())) else {
        anyhow::bail!("the file has every character: none is left to mark a path with");
    };

    let mut ctx = ElabCtx {
        tree: &tree,
        ast_id_map: &ast_id_map,
        parse: &parse,
        by_name,
        errors: Vec::new(),
        transition_times,
        top: None,
        open_nets: HashSet::new(),
        implicit,
        incompatible,
        natures,
        port_nets: Vec::new(),
        names: HashMap::new(),
        path: Vec::new(),
        at: None,
        at_instantiation: None,
        reported: HashSet::new(),
        inner: Vec::new(),
        untied: HashSet::new(),
        scopes: HashMap::new(),
        path_elements: HashMap::new(),
        tag,
        mark,
        level_mark,
        levels: Vec::new(),
    };

    let mut out = String::new();
    // the time of the last `default_transition that was written to `out`
    let mut written = None;
    for item in parse.tree().items() {
        match item {
            ast::Item::ModuleDecl(module_ast) => {
                let Some(name) = module_ast.name().map(|n| n.as_name()) else { continue };
                let Some(&module_id) = ctx.by_name.get(&name) else { continue };
                let time = ctx.transition_times[&module_id];
                if time != written {
                    // `{:?}` of a real number is read back as the same number; a time of
                    // zero is as no directive
                    out.push_str(&format!("`default_transition {:?}\n", time.unwrap_or(0.0)));
                    written = time;
                }
                ctx.top = Some(module_id);
                out.push_str(&ctx.flatten_top_level_module(module_id, &module_ast));
            }
            other => out.push_str(&other.syntax().text().to_string()),
        }
        out.push('\n');
    }

    if !ctx.errors.is_empty() {
        let errors = std::mem::take(&mut ctx.errors);
        return Err(InstantiationError(rendered(db, root_file, &parse, errors)).into());
    }

    // Enhancement-58: name the synthetic file by BASENAME only. The VFS holds
    // the canonicalized absolute root path, and this name is embedded in the
    // compiled .osdi as source-file provenance -- an absolute path would leak
    // the build machine's layout into the artifact (repo examples must stay
    // machine-portable). Diagnostics still render fine against the short name.
    let root_path = db.vfs().read().file_path(root_file).to_string();
    let base_name = root_path.rsplit(['/', '\\']).next().unwrap_or(root_path.as_str()).to_owned();
    // virtual paths must start with '/' (VfsPath::new_virtual_path)
    let synth_name = format!("/{}__elaborated.va", base_name);
    let (out, hierarchy) = take_levels(&out, ctx.level_mark, &ctx.levels);
    let file_id = db.vfs().write().add_virt_file(&synth_name, out.into());

    let include_dirs = db.include_dirs(root_file);
    db.set_include_dirs(file_id, include_dirs);
    let macro_flags = db.macro_flags(root_file);
    db.set_macro_flags(file_id, macro_flags);
    let overwrites = db.global_lint_overwrites(root_file);
    db.set_global_lint_overwrites(file_id, overwrites);

    db.set_root_file(file_id);
    db.set_hierarchy(hierarchy);
    Ok(())
}

/// The messages of this pass as one text. One that has the place of a port connection in
/// the syntax tree is written as the compiler writes its other messages, with the line of
/// the file below it. The first one has no "error: " in front of it: who prints the text
/// writes that.
fn rendered(
    db: &CompilationDB,
    root_file: FileId,
    parse: &Parse<SourceFile>,
    errors: Vec<(Option<TextRange>, String)>,
) -> String {
    let sm = db.sourcemap(root_file);
    let mut text = String::new();
    for (pos, (range, message)) in errors.into_iter().enumerate() {
        if pos != 0 {
            text.push_str("\nerror: ");
        }
        let Some(range) = range else {
            text.push_str(&message);
            continue;
        };
        let span = parse.to_file_span(range, &sm);
        let report = Report::error().with_message(message).with_labels(vec![Label {
            style: LabelStyle::Primary,
            file_id: span.file,
            range: span.range.into(),
            message: String::new(),
        }]);
        let mut buffer = Buffer::no_color();
        ConsoleSink::buffer(db, &mut buffer).add_report(report);
        let report = String::from_utf8_lossy(buffer.as_slice()).into_owned();
        text.push_str(report.trim_end().strip_prefix("error: ").unwrap_or(report.trim_end()));
    }
    text
}

struct ElabCtx<'a> {
    tree: &'a ItemTree,
    ast_id_map: &'a AstIdMap,
    parse: &'a Parse<SourceFile>,
    by_name: HashMap<Name, ItemTreeId<TreeModule>>,
    /// What cannot be flattened, and the place of the port connection that it is about
    errors: Vec<(Option<TextRange>, String)>,
    /// The time of the `default_transition that each module of the file follows, `None`
    /// where the simulator decides (no directive, or a time of zero)
    transition_times: HashMap<ItemTreeId<TreeModule>, Option<f64>>,
    /// The module of the file that is being flattened
    top: Option<ItemTreeId<TreeModule>>,
    /// The nets that this pass made for the ports that are left open
    open_nets: HashSet<String>,
    /// The nets that the port connections of a module use and the module does not declare
    /// (see [`implicit_nets`]), each with the discipline of the ports that it is connected
    /// to, once a connection has said it
    implicit: HashMap<ItemTreeId<TreeModule>, BTreeMap<String, Option<Name>>>,
    /// The pairs of disciplines of the file that are not compatible
    incompatible: HashSet<(Name, Name)>,
    /// The natures of the disciplines of the file
    natures: HashMap<Name, Natures>,
    /// The declarations of the nets that this pass made for ports of a discipline with a
    /// flow whose net has none, and what ties each to that net (see
    /// [`ElabCtx::check_disciplines`]). They are written at the end of the module that is
    /// being flattened: the nets of the module come first, and keep their names in the
    /// simulation.
    port_nets: Vec<String>,
    /// The names of the module that is being flattened, each with what has it: an item
    /// of the module, or an item of an instance whose items are written into the module
    /// already (see [`ElabCtx::claim`])
    names: HashMap<String, Origin>,
    /// The instance whose items are being written: the names of the instances from the
    /// module that is being flattened down to it (`x1`, `y[0]`)
    path: Vec<String>,
    /// The place of the first of them in the file
    at: Option<TextRange>,
    /// The place of the instantiation that the first of them is written in
    at_instantiation: Option<TextRange>,
    /// What has a name that an item of that instance gets, once a message has said so
    reported: HashSet<String>,
    /// The names of the inner scopes of the modules of the instances that are being
    /// written, from the first of [`ElabCtx::path`] down to the last (see
    /// [`ElabCtx::held_inside`])
    inner: Vec<InnerNames>,
    /// The bus ports that cannot be tied to their nets (see
    /// [`ElabCtx::render_instance_content`]), once a message has said so: by the place of
    /// the first instance and by the beginning of the message, which is that of every
    /// element of an array of instances
    untied: HashSet<(Option<TextRange>, String)>,
    /// The names of the instances whose items are written into the module that is being
    /// flattened, each by its place in it (see [`ElabCtx::path`]): what a path into an
    /// instance leads to (see [`ElabCtx::write_paths`])
    scopes: HashMap<Vec<String>, Scope>,
    /// What the paths of the module that is being flattened, and of the modules of its
    /// instances, select with an integer as its index (`x1.po[1]`): by the instance that
    /// the path leads into, as [`ElabCtx::path`] names it, the name of the item and the
    /// index (see [`ElabCtx::note_path_elements`])
    path_elements: HashMap<Vec<String>, BTreeSet<(String, i32)>>,
    /// The end of every name that this pass makes for a name of an inner scope (see
    /// [`ElabCtx::name_inner_scopes`]): `h0`, or the first of `h1`, `h2` and so on that is
    /// a part of no identifier of the file. Such a name is therefore no identifier of the
    /// file. It is no name that an item of an instance gets either (`x1__y__g`,
    /// `x1__open__q`, `x_m1__flow__d__1`, `x1__arr[0]`): what this pass puts around the
    /// identifiers of the file there has no `h`, and it begins with an underscore or a
    /// bracket where it follows an identifier.
    tag: String,
    /// A character that the file does not have and that this pass does not write: it marks
    /// the paths in the text that this pass writes (see [`PATH_NAME`])
    mark: char,
    /// Another such character. It marks what [`Hierarchy`] is made of in the text that
    /// this pass writes, each time with the mark again behind what it says: `<` and a
    /// number where the text of the instance `levels[number]` begins, `>` where it ends,
    /// and `=` and a number in front of a name that is written for the block or function
    /// `levels[number]` of the source. [`take_levels`] takes them out of the text of the
    /// file, whose places are known then. A mark says nothing of the source itself, where
    /// a name can have any character: a piece of text with one is read as it is without.
    level_mark: char,
    /// What those marks stand for: the instance as its names with periods between them
    /// (see [`ElabCtx::path`]), the name of the block or function
    levels: Vec<String>,
}

/// What has a name of the module that is being flattened
struct Origin {
    /// `net 'mid'`: the kind of the item and its name in its module
    item: String,
    /// The instance that has the item (see [`ElabCtx::path`]): empty for an item of the
    /// module that is being flattened
    path: Vec<String>,
    /// The module of the item
    module: String,
}

impl Origin {
    /// `module 'top'`, `instance 'x1.y' (module 'leaf')`
    fn owner(&self) -> String {
        if self.path.is_empty() {
            format!("module '{}'", self.module)
        } else {
            format!("instance '{}' (module '{}')", self.path.join("."), self.module)
        }
    }
}

/// The names that the inner scopes of the module of an instance declare, each with the item
/// that has it as a message names it (`variable 'x1__g' of block 'lb'`)
struct InnerNames {
    /// The module of the instance
    module: String,
    /// The names of its named blocks, see [`block_names`]
    blocks: HashMap<String, String>,
    /// The names of its analog functions, see [`function_names`]
    functions: HashMap<String, String>,
}

/// A binding for one syntactic port: either a single resolved net
/// (scalar port), or one resolved net per bit (bus port).
#[derive(Clone)]
enum PortBinding {
    Scalar(String),
    Bus(BTreeMap<i32, String>),
}

/// What a bus port of an instance is bound to
#[derive(Clone)]
struct BusPort {
    /// The net of every bit
    bits: BTreeMap<i32, String>,
    /// How a bit that is selected by an index which is no integer literal reaches
    /// these nets. `None` if it does not.
    by_index: Option<ByIndex>,
    /// A bit has a net that was made for a port that is left open, here or further up
    open: bool,
    /// The bits whose flow the module of the instance reads (`I(<d[1]>)`, or `I(pd[1])`
    /// with a branch that it declares for the port) or a path into the instance reads
    /// (`I(x1.pd[1])`), where its items are written as those of an instance: each with
    /// the branch whose flow is the flow into the bit, or `None` for a bit that nothing
    /// is connected to, where no flow enters. See [`find_port_flow_holes`].
    flows: BTreeMap<i32, Option<String>>,
    /// The net that such a bit is connected to: what a path to the bit is, which is
    /// written outside of the instance (see [`ElabCtx::flat_bus_port_bit`])
    outside: BTreeMap<i32, String>,
}

/// A bit of a bus port whose index is no integer literal (`p[i+1]` with a genvar,
/// ``p[`W-1]``) has no net that this pass could name: the index has its value where
/// the body is lowered. The bit-select stays one, of what the port is connected to.
#[derive(Clone)]
enum ByIndex {
    /// Bit `b` of the port is bit `b + offset` of the bus `base`
    Up { base: String, offset: i64 },
    /// Bit `b` of the port is bit `offset - b` of the bus `base`
    Down { base: String, offset: i64 },
    /// Every bit of the port is this net
    Net(String),
}

impl ByIndex {
    /// The map for a port whose bits are bound to the nets `bits`: to the bits of one
    /// bus, in its order or against it, or all to the same net. A port that is left
    /// open, in this instance or in one around it, has a new net for every bit and so
    /// no map, and neither has one that is connected to a concatenation of other nets.
    fn new(bits: &BTreeMap<i32, String>) -> Option<ByIndex> {
        let of_bus: Option<Vec<_>> = bits
            .iter()
            .map(|(bit, net)| bus_bit(net).map(|(base, actual)| (i64::from(*bit), base, actual)))
            .collect();
        if let Some(of_bus) = of_bus {
            let (bit, base, actual) = *of_bus.first()?;
            if of_bus.iter().all(|(_, other, _)| *other == base) {
                let (up, down) = (actual - bit, actual + bit);
                if of_bus.iter().all(|(bit, _, actual)| actual - bit == up) {
                    return Some(ByIndex::Up { base: ended(base), offset: up });
                }
                if of_bus.iter().all(|(bit, _, actual)| actual + bit == down) {
                    return Some(ByIndex::Down { base: ended(base), offset: down });
                }
            }
        }
        let mut nets = bits.values();
        let net = nets.next()?;
        nets.all(|other| other == net).then(|| ByIndex::Net(net.clone()))
    }

    /// The bit of the port that `index` selects, as the parent writes it
    fn select(&self, index: &str) -> String {
        match self {
            ByIndex::Up { base, offset: 0 } => format!("{base}[{index}]"),
            ByIndex::Up { base, offset } if *offset > 0 => format!("{base}[({index}) + {offset}]"),
            ByIndex::Up { base, offset } => format!("{base}[({index}) - {}]", -offset),
            ByIndex::Down { base, offset } => format!("{base}[{offset} - ({index})]"),
            ByIndex::Net(net) => net.clone(),
        }
    }

    /// The part of the bus that the bits of the port from `left` to `right` are, from the
    /// net of the bit `left` to that of the bit `right` (`p[0:2]`, `r[2:0]`). `None` for a
    /// port whose bits are all one net: that is no part of a bus.
    fn part(&self, left: i32, right: i32) -> Option<String> {
        let (left, right) = (i64::from(left), i64::from(right));
        match self {
            ByIndex::Up { base, offset } => {
                Some(format!("{base}[{}:{}]", left + offset, right + offset))
            }
            ByIndex::Down { base, offset } => {
                Some(format!("{base}[{}:{}]", offset - left, offset - right))
            }
            ByIndex::Net(_) => None,
        }
    }
}

/// The identifier with the name `name` in the text of the flattened file. "Escaped
/// identifiers shall start with the backslash character (\) and end with white space"
/// (Verilog-AMS 2023, 2.8.1): a name that is no simple identifier, or that is a keyword, is
/// written as one, with the white space. Such are the names that this pass makes of the
/// name of an instance and a name of its module where one of the two is such a name.
fn ident(name: &str) -> String {
    let simple = matches!(
        lexer::tokenize(name).as_slice(),
        [tok] if tok.kind == TokenKind::SimpleIdent
    );
    let reserved = Name::resolve(name);
    if simple && !is_keyword(name) && !reserved.is_reserved() && !reserved.is_reserved_compat() {
        name.to_owned()
    } else {
        format!("\\{name} ")
    }
}

/// Whether the simple identifier `text` is a keyword of the language. "A Verilog-AMS HDL
/// keyword preceded by an escape character is not interpreted as a keyword." (Verilog-AMS
/// 2023, 2.8.2): a name can be that of a keyword, and the keyword is no name. The word
/// `root` is a name ([`tokens::keyword`]).
fn is_keyword(text: &str) -> bool {
    tokens::keyword(text).is_some()
}

/// A piece of the source for the text of the flattened file, where other text follows it
/// without white space: an escaped identifier at its end gets the white space that ends it
fn ended(text: &str) -> String {
    let text = text.trim();
    match token_spans(text).last() {
        Some((.., TokenKind::EscapedIdent)) => format!("{text} "),
        _ => text.to_owned(),
    }
}

/// The name of the node of the net `net` of a port binding: `net`, or `bus[bit]`
fn node_name(net: &str) -> Name {
    match bus_bit(net) {
        Some((base, bit)) if i32::try_from(bit).is_ok() => {
            bus_bit_name(&Name::resolve(base), bit as i32)
        }
        _ => Name::resolve(net.trim()),
    }
}

/// The index that `text` starts with, if it is an integer literal with or without a minus
/// (`[1]`, `[ -1 ]`), a decimal number or an integer with a base (`['h1]`, `[ - 2 'sd 1 ]`,
/// see [`ast::Literal::int`]): its value, and its length in `text`. An integer literal has
/// no bracket, so the first one that closes is the end of the index.
fn literal_index(text: &str) -> Option<(i32, usize)> {
    let spans = token_spans(text);
    let mut tokens = spans.iter().filter(|span| !is_trivia(span.2));
    tokens.next().filter(|span| span.2 == TokenKind::OpenBracket)?;
    let close = spans.iter().find(|span| span.2 == TokenKind::CloseBracket)?;
    let index = tokens.take_while(|span| span.0 < close.0).map(|span| &text[span.0..span.1]);
    Some((ast::Literal::int(&index.collect::<Vec<_>>())?, close.1))
}

/// Reads `base[bit]`, the net of a bit of a bus as `bind_port` writes it
fn bus_bit(net: &str) -> Option<(&str, i64)> {
    let mut tokens = token_spans(net)
        .into_iter()
        .filter(|(.., kind)| !is_trivia(*kind))
        .map(|(start, end, kind)| (kind, &net[start..end]));
    let (TokenKind::SimpleIdent | TokenKind::EscapedIdent, base) = tokens.next()? else {
        return None;
    };
    let (TokenKind::OpenBracket, _) = tokens.next()? else { return None };
    let bit = match tokens.next()? {
        (TokenKind::Minus, _) => -tokens.next()?.1.parse::<i64>().ok()?,
        (_, bit) => bit.parse().ok()?,
    };
    let (TokenKind::CloseBracket, _) = tokens.next()? else { return None };
    tokens.next().is_none().then_some((base, bit))
}

/// The full renaming/binding context for rendering one module's body:
/// `subst` covers ordinary whole-identifier renames (nets, vars, params,
/// bus *base* names, ...); `bus_ports` covers bus-typed ports, which need
/// the token-sequence-aware substitution described in this module's doc
/// comment instead.
///
/// `given` and `connected` are what the instantiation says about the parameters and the
/// ports of the instance: the values of the hierarchy detection functions in its module
/// (see `find_detection_holes`).
#[derive(Default, Clone)]
struct Scope {
    subst: HashMap<String, String>,
    bus_ports: HashMap<Name, BusPort>,
    /// The parameters that the instantiation assigns a value
    given: HashSet<String>,
    /// The ports of the module, a bus port by the name of the bus, and whether the
    /// instantiation connects them
    connected: HashMap<String, bool>,
    /// The name of the module whose text is written with this scope
    module: String,
    /// The names of the instances of that module that a path can start with: an element
    /// of an array of instances has its index in its name (`x[0]`)
    instances: HashSet<String>,
    /// The instance whose items are written with this scope, as [`ElabCtx::path`] has it:
    /// empty for the module that is being flattened
    path: Vec<String>,
    /// The identifier of the module that is being flattened, where the items of an
    /// instance are written; empty for that module itself
    top: String,
    /// The names among `instances` and `module` that a named block in a block of the
    /// module has as well (see [`ElabCtx::path_names`])
    ambiguous: HashSet<String>,
    /// The ports of the module whose flow it reads (`I(<p>)`, `branch (<p>) pb;`), where
    /// its items are written as those of an instance: each with the branch whose flow is
    /// the flow into the port, or `None` for a port that is left open, where no flow
    /// enters. See [`find_port_flow_holes`].
    port_flows: HashMap<String, Option<String>>,
    /// The branches that the module declares for such a port (`branch (<p>) pb;`), each
    /// with its port and with the access function of the flow of that port
    port_branches: HashMap<String, (String, Option<String>)>,
    /// Those among `port_branches` that are declared for a bus port (`branch (<d>) pd;`):
    /// "A port branch is a vector branch if the port identifier is a vector port."
    /// (Verilog-AMS 2023, 3.12.1) Each with the bit of the port that an element is the
    /// branch of, by the index of the element. See [`port_element_flows`].
    port_elements: HashMap<Name, BTreeMap<i32, i32>>,
    /// The net that such a port is connected to: what a path to the port is, which is
    /// written outside of the instance (see [`ElabCtx::flat_path`])
    port_outside: HashMap<String, String>,
    /// The terminals of the vector branches of the module that are a bus port of it
    /// (`None`) or a part of one (its bounds), where its items are written as those of an
    /// instance: each with what is written in its place. See [`vector_terminals`].
    vector_terminals: HashMap<(Name, Option<(i32, i32)>), String>,
    /// The inner scopes of the module
    inner: Vec<InnerScope>,
    /// The names of those scopes that are written with a new name, each with that name (see
    /// [`ElabCtx::name_inner_scopes`])
    inner_names: HashMap<String, String>,
    /// What marks a path in the text that is written with this scope: [`ElabCtx::mark`]
    mark: char,
}

/// An inner scope of a module: a named block at any depth, or an analog function. "each
/// module instance and named begin-end block define a new branch of the hierarchy"
/// (Verilog-AMS 2023, 6.7): a name that it declares is that name inside of it, whatever the
/// module has under the name.
#[derive(Clone)]
struct InnerScope {
    /// Its place in the file
    range: Range<usize>,
    /// The name of the block, `None` for a function
    block: Option<String>,
    /// An analog function, or a block of one
    in_function: bool,
    /// The names that it declares
    names: HashSet<String>,
}

/// The names in `text`, a piece of the text of the module `module` that starts at `base` in
/// the file: the place of each in `text`, the name, whether it is a name of one of the inner
/// scopes `inner` of the module, and the kind of the token that follows it. The name of an
/// attribute is no name of the module.
///
/// A name is one of an inner scope where a scope around it declares it. A name behind a
/// period belongs to what the names in front of it lead to, from the first one on, as where
/// the module is compiled by itself: the first name is found from its place, and it leads
/// to a block of the scope that declares it, or to a block of the module (also behind the
/// name of the module, and behind `$root` and that name: `$root.leaf.lb.p`). A name behind
/// such a block is one of an inner scope where that block declares it (`lb.p`,
/// `leaf.lb.in.p`); behind anything else it is none: the port behind the name of the module
/// (`leaf.p`), and every name behind an instance, whose blocks are those of another module
/// (`x1.lb.p` beside a block `lb` with a `p` here).
fn names_in<'t>(
    text: &'t str,
    base: usize,
    module: &str,
    inner: &[InnerScope],
) -> Vec<(Range<usize>, &'t str, bool, Option<TokenKind>)> {
    let mut attribute_name = AttributeName::default();
    let tokens: Vec<_> = token_spans(text)
        .into_iter()
        .filter(|&(_, _, kind)| !attribute_name.is(kind) && !is_trivia(kind))
        .collect();
    let name_at = |i: usize| match *tokens.get(i)? {
        (start, end, TokenKind::SimpleIdent) if !is_keyword(&text[start..end]) => {
            Some(&text[start..end])
        }
        (start, end, TokenKind::EscapedIdent) => Some(&text[start + 1..end]),
        _ => None,
    };
    let kind = |i: usize| tokens.get(i).map(|token| token.2);
    // the innermost of the scopes around the place `at` that `is` holds for
    let around = |at: usize, is: &dyn Fn(usize, &InnerScope) -> bool| {
        let scopes = inner.iter().enumerate().filter(|(_, scope)| scope.range.contains(&at));
        scopes.filter(|(k, scope)| is(*k, scope)).min_by_key(|(_, scope)| scope.range.len())
    };
    // the block `name` of the scope `of`, or of the module
    let block_of = |of: Option<usize>, name: &str| {
        inner.iter().enumerate().position(|(k, scope)| {
            let parent = around(scope.range.start, &|other, _| other != k).map(|(k, _)| k);
            scope.block.as_deref() == Some(name) && parent == of
        })
    };
    let mut names = Vec::new();
    // what the names of a path lead to, up to its last period: a scope, or the module
    let mut led: Option<Option<usize>> = None;
    for (i, &(start, end, token)) in tokens.iter().enumerate() {
        let Some(name) = name_at(i) else {
            if token != TokenKind::Dot {
                led = None;
            }
            continue;
        };
        let behind = i > 0 && kind(i - 1) == Some(TokenKind::Dot);
        // `$root` and a period in front of the name of the module: a path as without them,
        // also where the first name of a path without them is no name of the module
        // (`module` is empty then, see [`Scope::own`])
        let root = behind && i > 1 && &text[tokens[i - 2].0..tokens[i - 2].1] == "$root";
        let scope = match (behind, led) {
            (false, _) => {
                around(base + start, &|_, scope| scope.names.contains(name)).map(|(k, _)| k)
            }
            (true, Some(Some(k))) => Some(k).filter(|_| inner[k].names.contains(name)),
            (true, _) => None,
        };
        led = match (behind, led) {
            _ if kind(i + 1) != Some(TokenKind::Dot) => None,
            (false, _) if scope.is_none() && name == module => Some(None),
            (true, None) if root => Some(None),
            (true, Some(Some(_))) | (true, None) if scope.is_none() => None,
            _ => block_of(scope, name).map(Some),
        };
        names.push((start..end, name, scope.is_some(), kind(i + 1)));
    }
    names
}

impl Scope {
    /// The name of the module where it is the first name of a path without `$root` in
    /// front, and nothing where an instance of the module or an item of it has that
    /// name: "The ambiguity is resolved by giving priority to the local scope and thereby
    /// preventing access to the top-level path." (Verilog-AMS 2023, 6.2.1) Behind `$root`
    /// the name is the module wherever it stands.
    fn own(&self) -> &str {
        match self.instances.contains(&self.module) || self.subst.contains_key(&self.module) {
            true => "",
            false => &self.module,
        }
    }

    /// What is written for `name` where it is a name of an inner scope of the module: its
    /// new name; the name itself for one that is spelled like a port of the module, which
    /// is the net at the port everywhere else; and for one that is spelled like a
    /// parameter which the instantiation assigns, or like an alias of one, what that item
    /// of the module is written with (`$param_given` of it is that of the scope). `None`
    /// for any other name: it is written as the same word is elsewhere.
    fn inner_name(&self, name: &str) -> Option<String> {
        let own = || self.subst.get(name).cloned().unwrap_or_else(|| ident(name));
        let new = self.inner_names.get(name).cloned();
        new.or_else(|| self.connected.contains_key(name).then(|| ident(name)))
            .or_else(|| self.given.contains(name).then(own))
    }

    /// The places of such names of its inner scopes in `text`, a piece of the text of the
    /// module that starts at `base` in the file, each with what is written for the name:
    /// holes for [`render_with_holes`]. They are kept beside the text and not in it: no
    /// character of a file is a mark of one (a comment and a string can have any).
    fn inner_holes(&self, text: &str, base: usize) -> Vec<(Range<usize>, String)> {
        if self.inner.is_empty() {
            return Vec::new();
        }
        let names = names_in(text, base, self.own(), &self.inner).into_iter();
        let inner = names.filter(|&(_, _, is_inner, _)| is_inner);
        inner.filter_map(|(place, name, ..)| Some((place, self.inner_name(name)?))).collect()
    }
}

/// A path into an instance in the text that [`render_with_holes`] writes: the mark
/// ([`ElabCtx::mark`]), the names of the instances down to the module that the path is
/// written in with [`PATH_NAME`] between them, [`PATH_FROM`], the names of the path with
/// [`PATH_NAME`] between them, and the mark again. [`ElabCtx::write_paths`] writes the name
/// that the item has in the flattened module in its place, once every instance of the
/// module has its names: the path can be written in front of the instantiation.
///
/// No text of the file is read as such a path. The mark is a character that the file does
/// not have, also not in a comment, a string or an escaped name, and that this pass does
/// not write. The two others are white space, which ends a name: no name has one.
const PATH_NAME: char = ' ';
const PATH_FROM: char = '\n';

/// Tries to constant-fold a `[msb:lsb]` instance-array range, mirroring
/// `hir_def::item_tree::lower::fold_width_range` (private to that crate).
fn fold_width_range(range: &ast::Range) -> Option<(i32, i32)> {
    let msb = range.start()?.as_constexprval()?;
    let lsb = range.end()?.as_constexprval()?;
    match (msb, lsb) {
        (ConstExprValue::Int(msb), ConstExprValue::Int(lsb)) => Some((msb, lsb)),
        _ => None,
    }
}

/// Whether `text` has a transition filter that can get its rise and fall time from a
/// `default_transition: "If neither rise_time nor fall_time are specified or are equal to
/// zero (0.0), the rise and fall time default to the value defined by `default_transition."
/// (Verilog-AMS 2023, 4.5.8). A filter with a rise or a fall time that is written as a
/// positive number never does; what any other expression is, is known where the model runs.
fn has_filter_of_the_default_transition(text: &str) -> bool {
    let tokens: Vec<_> =
        token_spans(text).into_iter().filter(|&(_, _, kind)| !is_trivia(kind)).collect();
    let is_positive_number = |arg: &[(usize, usize, TokenKind)]| match *arg {
        [(start, end, TokenKind::Literal { kind: LiteralKind::Int | LiteralKind::Float { .. } })] =>
        {
            // the digits in front of an exponent or a scale factor
            let digits = text[start..end].split(|c: char| c.is_ascii_alphabetic()).next();
            digits.is_some_and(|digits| digits.contains(|c: char| ('1'..='9').contains(&c)))
        }
        _ => false,
    };
    for (pos, &(start, end, kind)) in tokens.iter().enumerate() {
        let is_call = kind == TokenKind::SimpleIdent
            && &text[start..end] == "transition"
            && tokens.get(pos + 1).is_some_and(|open| open.2 == TokenKind::OpenParen);
        if !is_call {
            continue;
        }
        // the arguments of the call: what stands between its commas
        let mut args = vec![pos + 2];
        let mut depth = 0u32;
        let mut close = tokens.len();
        for (i, token) in tokens.iter().enumerate().skip(pos + 2) {
            match token.2 {
                TokenKind::OpenParen | TokenKind::OpenBracket | TokenKind::OpenBrace => depth += 1,
                TokenKind::ArrStart | TokenKind::AttrOpenParen => depth += 1,
                TokenKind::CloseParen if depth == 0 => {
                    close = i;
                    break;
                }
                TokenKind::CloseParen | TokenKind::CloseBracket | TokenKind::CloseBrace => {
                    depth = depth.saturating_sub(1)
                }
                TokenKind::AttrCloseParen => depth = depth.saturating_sub(1),
                TokenKind::Comma if depth == 0 => args.push(i + 1),
                _ => (),
            }
        }
        let arg = |n: usize| {
            let begin = *args.get(n)?;
            let end = args.get(n + 1).map_or(close, |next| next - 1);
            tokens.get(begin..end)
        };
        if !(arg(2).is_some_and(is_positive_number) || arg(3).is_some_and(is_positive_number)) {
            return true;
        }
    }
    false
}

fn is_trivia(kind: TokenKind) -> bool {
    matches!(kind, TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment { .. })
}

/// The tokens of `text` with their place in it: (start, end, kind)
///
/// An attribute instance behind a name ("analog_function_identifier { attribute_instance }
/// ( analog_expression { , analog_expression } )", Verilog-AMS 2023, Syntax 4-6) is white
/// space here: what this pass reads of a call from its tokens is read of `I (* k *) (<p>)`
/// as it is of `I(<p>)`. Such an attribute instance has no effect, and no name in it is one
/// of the module.
fn token_spans(text: &str) -> Vec<(usize, usize, TokenKind)> {
    let (mut pos, mut name, mut blank) = (0usize, false, false);
    lexer::tokenize(text)
        .into_iter()
        .map(|tok| {
            let start = pos;
            pos += usize::from(tok.len);
            blank |= name && tok.kind == TokenKind::AttrOpenParen;
            let kind = if blank { TokenKind::Whitespace } else { tok.kind };
            blank &= tok.kind != TokenKind::AttrCloseParen;
            if !is_trivia(kind) {
                let ident = matches!(kind, TokenKind::SimpleIdent | TokenKind::EscapedIdent);
                name = ident && !is_keyword(&text[start..pos]);
            }
            (start, pos, kind)
        })
        .collect()
}

/// A bit-select `port '[' index ']'` of a bus port in a piece of text
struct BitSelect {
    port: Name,
    /// The place of the whole bit-select
    range: Range<usize>,
    /// The place of the index, without the space around it
    index: Range<usize>,
    /// The bit, if the index is an integer literal, with or without a minus: a decimal
    /// number or an integer with a base (`d[1]`, `d[-1]`, `d['h1]`, `d[ - 2 'sd 1 ]`). "The
    /// second form specifies a based constant" (Verilog-AMS 2023, 2.6.1) of an integer, and
    /// it selects the bit that its value selects.
    literal: Option<i32>,
}

/// Scans `text` for the bit-selects of the bus ports that `is_bus_port` names. A
/// part-select (`port[msb:lsb]`) is none: it stands in the port list of an instance,
/// where `bind_port` reads it from the syntax tree.
fn bus_port_selects(
    text: &str,
    module: &str,
    is_bus_port: impl Fn(&Name) -> bool,
) -> Vec<BitSelect> {
    let spans = token_spans(text);
    let next_token = |mut i: usize| {
        while i < spans.len() && is_trivia(spans[i].2) {
            i += 1;
        }
        i
    };
    // A name behind a period is a name of what the path has led to, and no port of the
    // module `module`: `x1.d[0]` is a bit of the bus `d` of the instance `x1`. Behind the
    // name of the module itself it is one (`leaf.d[0]` in `leaf`), and behind any name that
    // `$root` and a period are in front of, which is the module (`$root.leaf.d[0]`).
    let token_before = |i: usize| (0..i).rev().find(|&i| !is_trivia(spans[i].2));
    let behind_a_path = |i: usize| {
        let Some(period) = token_before(i).filter(|&i| spans[i].2 == TokenKind::Dot) else {
            return false;
        };
        token_before(period).map_or(true, |i| {
            let (start, end, kind) = spans[i];
            let root = token_before(i).and_then(token_before);
            match kind {
                _ if root.is_some_and(|i| &text[spans[i].0..spans[i].1] == "$root") => false,
                TokenKind::SimpleIdent => &text[start..end] != module,
                TokenKind::EscapedIdent => &text[start + 1..end] != module,
                _ => true,
            }
        })
    };

    let mut selects = Vec::new();
    let mut i = 0usize;
    while i < spans.len() {
        let (start, end, kind) = spans[i];
        i += 1;
        if !matches!(kind, TokenKind::SimpleIdent | TokenKind::EscapedIdent) {
            continue;
        }
        let port = Name::resolve(&text[start..end]);
        let open = next_token(i);
        if !is_bus_port(&port)
            || spans.get(open).map(|span| span.2) != Some(TokenKind::OpenBracket)
            || behind_a_path(i - 1)
        {
            continue;
        }

        // the bracket that closes the index, and the tokens of the index
        let mut depth = 1;
        let mut index: Vec<usize> = Vec::new();
        // the `:` of a part-select is not that of a `?:`
        let mut conditions = 0;
        let mut is_part_select = false;
        let mut close = open + 1;
        while let Some(&(.., kind)) = spans.get(close) {
            match kind {
                TokenKind::OpenBracket => depth += 1,
                TokenKind::CloseBracket => depth -= 1,
                TokenKind::Question => conditions += 1,
                TokenKind::Colon if conditions == 0 => is_part_select = true,
                TokenKind::Colon => conditions -= 1,
                _ => (),
            }
            if depth == 0 {
                break;
            }
            if !is_trivia(kind) {
                index.push(close);
            }
            close += 1;
        }
        let (Some(&first), Some(&last)) = (index.first(), index.last()) else { continue };
        if depth != 0 || is_part_select {
            continue;
        }

        let token = |i: usize| &text[spans[i].0..spans[i].1];
        let literal = ast::Literal::int(&index.iter().map(|&i| token(i)).collect::<Vec<_>>());
        selects.push(BitSelect {
            port,
            range: start..spans[close].1,
            index: spans[first].0..spans[last].1,
            literal,
        });
        i = close + 1;
    }
    selects
}

/// Finds the bit-selects of the bus ports of `scope` in `text`, producing one hole per
/// bit-select that replaces the *entire* sequence with the resolved text (see this
/// module's doc comment for why a bus port can't use plain whole-identifier
/// substitution): the net of the bit for an integer literal, the bit-select of what the
/// port is connected to for any other index. A bus port reference with no matching bit
/// entry, or not immediately followed by a bit-select, is left alone (degrading to a
/// plain, unresolved identifier -- the same graceful "downstream diagnostic instead of
/// a crash" fallback used elsewhere in this pass).
fn find_bus_port_holes(text: &str, scope: &Scope) -> Vec<(Range<usize>, String)> {
    if scope.bus_ports.is_empty() {
        return Vec::new();
    }
    let mut holes = Vec::new();
    let is_bus_port = |port: &Name| scope.bus_ports.contains_key(port);
    for select in bus_port_selects(text, scope.own(), is_bus_port) {
        let port = &scope.bus_ports[&select.port];
        let resolved = match select.literal {
            Some(bit) => port.bits.get(&bit).cloned(),
            // the names in the index are those of the instance (its genvars)
            None => port
                .by_index
                .as_ref()
                .map(|map| map.select(&apply_rename(&text[select.index.clone()], scope))),
        };
        if let Some(resolved) = resolved {
            holes.push((select.range, resolved));
        }
    }
    holes
}

/// Finds the hierarchy detection functions in `text` whose value the instantiation
/// fixes, producing one hole for each call with its value. "Note that the return values
/// of these functions shall be constant during a simulation; the value is fixed during
/// elaboration." (Verilog-AMS 2023, 9.19)
///
/// `$param_given`: "The return value shall be one (1) if the parameter was overridden,
/// either by a defparam statement or by a module instance parameter value assignment,
/// and zero (0) otherwise." A parameter that the instantiation does not assign keeps
/// its function, of the parameter of the instance (`$param_given(x1__g)`): the
/// simulator can set that one.
///
/// `$port_connected`: "The return value shall be one (1) if the port was connected to a
/// net (by order or by name) when the module was instantiated, and zero (0) otherwise.
/// Note that the port may be connected to a net that has no other connections, but
/// $port_connected() shall still return one." Whether the net is connected further up
/// does not count either: in the example of the standard "the filter for vout_q of clk2
/// is implemented, because it vout_q is connected on clk2's instantiation line".
fn find_detection_holes(text: &str, scope: &Scope) -> Vec<(Range<usize>, String)> {
    if scope.given.is_empty() && scope.connected.is_empty() {
        return Vec::new();
    }
    let spans = token_spans(text);
    let next_token = |mut i: usize| {
        while i < spans.len() && is_trivia(spans[i].2) {
            i += 1;
        }
        i
    };
    let kind = |i: usize| spans.get(i).map(|span| span.2);

    let mut holes = Vec::new();
    for (i, &(start, end, _)) in spans.iter().enumerate() {
        let of_a_port = match (spans[i].2, &text[start..end]) {
            (TokenKind::SystemCallIdent, "$param_given") => false,
            (TokenKind::SystemCallIdent, "$port_connected") => true,
            _ => continue,
        };
        let open = next_token(i + 1);
        let mut arg = next_token(open + 1);
        // `$root` and a period in front of the name of the module: the path is what it is
        // without them (`$param_given($root.leaf.g)`, `$port_connected($root.leaf.c)`)
        let rooted = spans.get(arg).is_some_and(|&(start, end, _)| &text[start..end] == "$root");
        if rooted {
            arg = next_token(next_token(arg + 1) + 1);
        }
        // the name of the module itself in front of the name (`$param_given(leaf.g)`)
        let own = if rooted { scope.module.as_str() } else { scope.own() };
        let is_module = spans.get(arg).map_or(false, |&(start, end, kind)| match kind {
            TokenKind::SimpleIdent => &text[start..end] == own,
            TokenKind::EscapedIdent => &text[start + 1..end] == own,
            _ => false,
        });
        if is_module && kind(next_token(arg + 1)) == Some(TokenKind::Dot) {
            arg = next_token(next_token(arg + 1) + 1);
        }
        let name = match (kind(open), spans.get(arg)) {
            (Some(TokenKind::OpenParen), Some(&(start, end, TokenKind::SimpleIdent))) => {
                &text[start..end]
            }
            // without the backslash: see `render_with_holes`
            (Some(TokenKind::OpenParen), Some(&(start, end, TokenKind::EscapedIdent))) => {
                &text[start + 1..end]
            }
            _ => continue,
        };
        // the parenthesis that closes the call: behind the name, or behind the index of
        // a bit of a bus port (`$port_connected(d[0])`)
        let mut close = next_token(arg + 1);
        if of_a_port && kind(close) == Some(TokenKind::OpenBracket) {
            let mut depth = 0;
            while let Some(kind) = kind(close) {
                match kind {
                    TokenKind::OpenBracket => depth += 1,
                    TokenKind::CloseBracket => depth -= 1,
                    _ => (),
                }
                close += 1;
                if depth == 0 {
                    break;
                }
            }
            close = next_token(close);
        }
        if kind(close) != Some(TokenKind::CloseParen) {
            continue;
        }
        let value = if of_a_port {
            scope.connected.get(name).copied()
        } else {
            scope.given.contains(name).then_some(true)
        };
        if let Some(value) = value {
            holes.push((start..spans[close].1, if value { "1" } else { "0" }.to_owned()));
        }
    }
    holes
}

/// The flow that the index `index` selects, which is no integer literal and has its value
/// where the body is lowered: `flows` are the values of the index that select a flow, each
/// with the branch whose flow it is, or `None` where no flow enters. The flow of a branch
/// is read with the access function `access`.
fn flow_by_index<'a>(
    index: &str,
    access: &str,
    flows: impl DoubleEndedIterator<Item = (i32, &'a Option<String>)>,
) -> String {
    let mut flow = "0.0".to_owned();
    for (value, tie) in flows.rev() {
        let of_value = match tie {
            Some(tie) => format!("{access}({tie})"),
            None => "0.0".to_owned(),
        };
        let value = if value < 0 { format!("({value})") } else { value.to_string() };
        flow = format!("(({index}) == {value} ? {of_value} : {flow})");
    }
    flow
}

/// The flow of an element of the branch of a bus port (`I(pd[1])` with `branch (<d>) pd;`)
/// in a piece of text
struct ElementFlow {
    /// The element: the name of the branch (as the `port` of the bit-select), and its
    /// index
    select: BitSelect,
    /// The place of the access function
    access: Range<usize>,
    /// The place of the whole call
    call: Range<usize>,
}

/// Scans `text` for the flows of the elements of the branches that the module `module`
/// declares for its bus ports (`scope.port_elements`): `access ( branch [ index ] )`, with
/// the access function of the flow of the port, as the flow of the branch of a port that
/// is one net is found (see [`find_port_flow_holes`]). The name of the module can stand
/// in front of that of the branch (`I(leaf.pd[1])`).
///
/// "A port branch is a vector branch if the port identifier is a vector port." (Verilog-AMS
/// 2023, 3.12.1) As the item tree declares its elements, element 0 is the branch of the
/// leftmost bit of the port as it is declared, and a range on the name of the branch names
/// the elements from there. In the module of an instance the flow of an element is the
/// flow into its bit: `I(pd[1])` is what `I(<d[bit]>)` is for the bit of the element 1,
/// and the bits that are behind a branch for it are those that `I(<d[bit]>)` would have
/// there (see [`ElabCtx::render_instance_content`]).
fn port_element_flows(text: &str, module: &str, scope: &Scope) -> Vec<ElementFlow> {
    if scope.port_elements.is_empty() {
        return Vec::new();
    }
    let is_branch = |name: &Name| scope.port_elements.contains_key(name);
    let selects = bus_port_selects(text, module, is_branch);
    if selects.is_empty() {
        return Vec::new();
    }
    let tokens: Vec<_> =
        token_spans(text).into_iter().filter(|&(_, _, kind)| !is_trivia(kind)).collect();
    let kind = |i: usize| tokens.get(i).map(|token| token.2);
    let flow_of = |select: BitSelect| {
        let first = tokens.iter().position(|token| token.0 == select.range.start)?;
        let last = tokens.iter().position(|token| token.1 == select.range.end)?;
        // the name of the module and its period in front of the branch
        let open = match kind(first.checked_sub(1)?) {
            Some(TokenKind::Dot) => first.checked_sub(3)?,
            _ => first - 1,
        };
        let &(start, end, access_kind) = tokens.get(open.checked_sub(1)?)?;
        let access = match access_kind {
            TokenKind::SimpleIdent => &text[start..end],
            TokenKind::EscapedIdent => &text[start + 1..end],
            _ => return None,
        };
        let (_, flow_access) = scope.port_branches.get(&*select.port)?;
        let is_call = kind(open) == Some(TokenKind::OpenParen)
            && kind(last + 1) == Some(TokenKind::CloseParen)
            && flow_access.as_deref() == Some(access);
        is_call.then(|| ElementFlow { select, access: start..end, call: start..tokens[last + 1].1 })
    };
    selects.into_iter().filter_map(flow_of).collect()
}

/// The flow into a port of an instance, in the text of the module of that instance.
///
/// "The port access function accesses the flow into a port of a module." (Verilog-AMS 2023,
/// 5.4.3) The port of an instance whose flow the module reads is a net of the instance,
/// and a branch with a potential of zero leads to it from the net that the port is
/// connected to (see [`ElabCtx::render_instance_content`]): what enters the instance at
/// the port flows through that branch, and through nothing else. So `I(<p>)` is the flow
/// of that branch, `I(tie)`, and so is the flow of a branch that the module declares for
/// the port (`branch (<p>) pb;`, whose name is written as the name of that branch). No
/// flow enters at a port that is left open: `I(<q>)` and `I(qb)` are `(0.0)` there. The
/// name of such a branch can be that of a variable of a named block as well, so only the
/// access function of the flow of the port makes `qb` that branch here.
///
/// The flow into a bit of a bus port (`I(<d[1]>)`) is the flow of the branch into that
/// bit. An index that is no integer literal (a genvar of a loop, a constant expression)
/// has its value where the body is lowered, so the flow is written for every value that
/// selects a bit: `((i) == 0 ? I(tie0) : ((i) == 1 ? I(tie1) : 0.0))`. An index that
/// selects no bit of the bus is an error of the module on its own, with its place in the
/// source.
///
/// The flow of an element of the branch that the module declares for a bus port (`branch
/// (<d>) pd;`, `I(pd[1])`) is the flow into the bit of that element, and is written as
/// that one is: see [`port_element_flows`].
fn find_port_flow_holes(text: &str, scope: &Scope) -> Vec<(Range<usize>, String)> {
    let bus_flows = scope.bus_ports.values().any(|port| !port.flows.is_empty());
    if scope.port_flows.is_empty() && !bus_flows {
        return Vec::new();
    }
    let mut holes = Vec::new();
    for flow in port_element_flows(text, scope.own(), scope) {
        let branch = &flow.select.port;
        let port = scope.port_branches.get(&**branch).map(|(port, _)| Name::resolve(port));
        let Some(port) = port.and_then(|port| scope.bus_ports.get(&port)) else { continue };
        let elements = &scope.port_elements[branch];
        match flow.select.literal {
            Some(element) => match elements.get(&element).and_then(|bit| port.flows.get(bit)) {
                Some(Some(tie)) => holes.push((flow.select.range, tie.clone())),
                Some(None) => holes.push((flow.call, "(0.0)".to_owned())),
                // no element of the branch: reported for the module on its own
                None => (),
            },
            None => {
                // the names in the index are those of the instance (its genvars)
                let index = apply_rename(&text[flow.select.index.clone()], scope);
                let access = apply_rename(&text[flow.access.clone()], scope);
                // by the bit, as the flow into a bit that such an index selects is written
                let of_element = |bit: &i32| elements.iter().find(|(_, of)| *of == bit);
                let flows =
                    port.flows.iter().filter_map(|(bit, tie)| Some((*of_element(bit)?.0, tie)));
                holes.push((flow.call, flow_by_index(&index, &access, flows)));
            }
        }
    }
    let spans = token_spans(text);
    let next_token = |mut i: usize| {
        while i < spans.len() && is_trivia(spans[i].2) {
            i += 1;
        }
        i
    };
    let kind = |i: usize| spans.get(i).map(|span| span.2);
    // the name of an identifier, without the backslash of an escaped one
    let name = |i: usize| match spans.get(i) {
        Some(&(start, end, TokenKind::SimpleIdent)) => Some(&text[start..end]),
        Some(&(start, end, TokenKind::EscapedIdent)) => Some(&text[start + 1..end]),
        _ => None,
    };

    for (i, &(start, _, _)) in spans.iter().enumerate() {
        // the access function and its parenthesis
        if name(i).is_none() {
            continue;
        }
        let open = next_token(i + 1);
        if kind(open) != Some(TokenKind::OpenParen) {
            continue;
        }
        let first = next_token(open + 1);
        // `access ( < port [ index ] > )`, with a bit of a bus port
        if kind(first) == Some(TokenKind::Lt) {
            let port = next_token(first + 1);
            let bracket = next_token(port + 1);
            let flows = name(port)
                .filter(|_| kind(bracket) == Some(TokenKind::OpenBracket))
                .and_then(|port| scope.bus_ports.get(&Name::resolve(port)))
                .map(|port| &port.flows);
            if let Some(flows) = flows {
                // the bracket that closes the index, and the tokens of the index
                let mut depth = 1;
                let mut index: Vec<usize> = Vec::new();
                let mut closing = bracket + 1;
                while let Some(kind) = kind(closing) {
                    match kind {
                        TokenKind::OpenBracket => depth += 1,
                        TokenKind::CloseBracket => depth -= 1,
                        _ => (),
                    }
                    if depth == 0 {
                        break;
                    }
                    if !is_trivia(kind) {
                        index.push(closing);
                    }
                    closing += 1;
                }
                let gt = next_token(closing + 1);
                let close = next_token(gt + 1);
                let (Some(&first_of_index), Some(&last_of_index)) = (index.first(), index.last())
                else {
                    continue;
                };
                if depth != 0
                    || kind(gt) != Some(TokenKind::Gt)
                    || kind(close) != Some(TokenKind::CloseParen)
                {
                    continue;
                }
                let token = |i: usize| &text[spans[i].0..spans[i].1];
                let literal: Option<i32> = match index[..] {
                    [literal] => token(literal).parse().ok(),
                    [minus, literal] if kind(minus) == Some(TokenKind::Minus) => {
                        token(literal).parse::<i32>().ok().map(|bit| -bit)
                    }
                    _ => None,
                };
                let call = start..spans[close].1;
                match literal {
                    Some(bit) => match flows.get(&bit) {
                        Some(Some(tie)) => holes.push((spans[first].0..spans[gt].1, tie.clone())),
                        Some(None) => holes.push((call, "(0.0)".to_owned())),
                        // no bit of the bus: reported for the module on its own
                        None => (),
                    },
                    None => {
                        // the names in the index are those of the instance (its genvars)
                        let index = &text[spans[first_of_index].0..spans[last_of_index].1];
                        let index = apply_rename(index, scope);
                        let access = apply_rename(&text[start..spans[i].1], scope);
                        let flows = flows.iter().map(|(bit, tie)| (*bit, tie));
                        holes.push((call, flow_by_index(&index, &access, flows)));
                    }
                }
                continue;
            }
        }
        // `access ( < port > )`, or `access ( branch )` with a branch of a port
        let (port, inner, close) = if kind(first) == Some(TokenKind::Lt) {
            let port = next_token(first + 1);
            let gt = next_token(port + 1);
            let (Some(port_name), Some(TokenKind::Gt)) = (name(port), kind(gt)) else {
                continue;
            };
            (port_name, spans[first].0..spans[gt].1, next_token(gt + 1))
        } else {
            let branch = name(first).and_then(|branch| scope.port_branches.get(branch));
            let Some((port, access)) = branch else { continue };
            if access.as_deref() != name(i) {
                continue;
            }
            (port.as_str(), spans[first].0..spans[first].1, next_token(first + 1))
        };
        if kind(close) != Some(TokenKind::CloseParen) {
            continue;
        }
        match scope.port_flows.get(port) {
            Some(Some(tie)) => holes.push((inner, tie.clone())),
            Some(None) => holes.push((start..spans[close].1, "(0.0)".to_owned())),
            None => (),
        }
    }
    holes
}

/// Rewrites `text`'s `SimpleIdent` tokens using `scope.subst` (exact
/// whole-token match only), while replacing each byte range in `holes`
/// (given relative to the start of `text`; combined with `scope`'s own
/// bus-port holes and sorted internally) with its associated *already
/// fully-resolved* replacement text verbatim -- tokens inside a hole are
/// never individually inspected/renamed, which is what makes composing
/// renamed scopes (an already-flattened nested instance's text, or a
/// parent-scope override expression) correct: opaque foreign text is never
/// accidentally re-renamed using the wrong scope's `subst`.
fn render_with_holes(text: &str, holes: &[(Range<usize>, String)], scope: &Scope) -> String {
    let mut all_holes = find_bus_port_holes(text, scope);
    all_holes.extend(find_detection_holes(text, scope));
    all_holes.extend(find_port_flow_holes(text, scope));
    // What a hole of the caller replaces is no name that these three look for: a name of
    // an inner scope (`$param_given(g)` under a parameter `g` of a block), the default
    // value of a parameter that the instantiation assigns (`= $param_given(g)`).
    let around = |found: &Range<usize>, hole: &Range<usize>| {
        found.start <= hole.start && hole.end <= found.end
    };
    all_holes.retain(|(found, _)| !holes.iter().any(|(hole, _)| around(found, hole)));
    all_holes.extend(holes.iter().cloned());
    all_holes.sort_by_key(|(r, _)| r.start);
    // A hole inside of another one is a part of what that one replaces: the bit of a bus
    // port in `$port_connected(d[0])`, a function in the default value of a parameter
    // that the instantiation assigns.
    let mut end = 0;
    all_holes.retain(|(range, _)| {
        let outside = range.start >= end;
        if outside {
            end = range.end;
        }
        outside
    });

    let spans = token_spans(text);
    let mut out = String::with_capacity(text.len());
    let mut holes = all_holes.iter().peekable();
    // The name of an attribute is no name of the module: `(* desc = "..." *)` at a
    // parameter of a module that has a parameter `desc`, `(* type = "instance" *)` in a
    // module with a parameter `type`. It is the name that follows `(*`, and the one that
    // follows a comma of the list.
    let mut attribute_name = AttributeName::default();

    // The names of the paths of the text: a name is one of the module where it is the
    // first of its path, and what follows a period is a name of what the path has led to.
    let name_at = |i: usize| -> Option<&str> {
        let &(start, end, kind) = spans.get(i)?;
        if all_holes.iter().any(|(hole, _)| start < hole.end && hole.start < end) {
            return None;
        }
        match kind {
            TokenKind::SimpleIdent if !is_keyword(&text[start..end]) => Some(&text[start..end]),
            TokenKind::EscapedIdent => Some(&text[start + 1..end]),
            _ => None,
        }
    };
    let next_token = |mut i: usize| {
        while spans.get(i).map_or(false, |span| is_trivia(span.2)) {
            i += 1;
        }
        i
    };
    let token_before = |i: usize| (0..i).rev().find(|&i| !is_trivia(spans[i].2));
    // "Hierarchical names consist of instance names separated by periods, where an instance
    // name can be an array element." (Verilog-AMS 2023, 6.7): the name at `i` with an index
    // that a period follows is the element of an array of instances that has this number
    // (`x[0].mid`), under the name that [`ElabCtx::path`] has for it. The index is an
    // integer number with or without a sign: any other one is a syntax error of the source.
    // An index that no period follows selects a bit of a bus, and is no part of the name.
    // The place of the last token of the name with its index, and the name.
    let segment_at = |i: usize| -> Option<(usize, Cow<str>)> {
        let name = name_at(i)?;
        let index = || {
            let open = next_token(i + 1);
            if spans.get(open)?.2 != TokenKind::OpenBracket {
                return None;
            }
            let mut number = next_token(open + 1);
            let sign = spans.get(number)?.2;
            if matches!(sign, TokenKind::Minus | TokenKind::Plus) {
                number = next_token(number + 1);
            }
            let &(start, end, TokenKind::Literal { kind: LiteralKind::Int }) = spans.get(number)?
            else {
                return None;
            };
            let value: i32 = text[start..end].replace('_', "").parse().ok()?;
            let close = next_token(number + 1);
            if spans.get(close)?.2 != TokenKind::CloseBracket {
                return None;
            }
            let period = next_token(close + 1);
            if spans.get(period)?.2 != TokenKind::Dot {
                return None;
            }
            Some((close, if sign == TokenKind::Minus { -value } else { value }))
        };
        Some(match index() {
            Some((close, index)) => (close, Cow::Owned(format!("{name}[{index}]"))),
            None => (i, Cow::Borrowed(name)),
        })
    };
    // the name that follows a period behind the token at `last`: its place, the place of
    // its last token, and the name
    let name_behind = |last: usize| {
        let period = next_token(last + 1);
        if spans.get(period).map(|span| span.2) != Some(TokenKind::Dot) {
            return None;
        }
        let name = next_token(period + 1);
        segment_at(name).map(|(end, text)| (name, end, text))
    };
    let is_root = |i: usize| {
        spans[i].2 == TokenKind::SystemCallIdent && &text[spans[i].0..spans[i].1] == "$root"
    };
    // behind `$root` and a period: the name of the module, whatever else has that name
    let rooted = |i: usize| {
        let period = token_before(i).filter(|&period| spans[period].2 == TokenKind::Dot);
        period.and_then(token_before).is_some_and(is_root)
    };
    let first_of_path = |i: usize| match token_before(i) {
        Some(period) if spans[period].2 == TokenKind::Dot => rooted(i),
        _ => true,
    };
    // the tokens up to this one are written already
    let mut written = 0;

    for (i, &(start, end, kind)) in spans.iter().enumerate() {
        let is_attribute_name = attribute_name.is(kind);
        if i < written {
            continue;
        }

        if let Some((range, replacement)) = holes.peek() {
            if start >= range.start && start < range.end {
                if start == range.start {
                    out.push_str(&ended(replacement));
                }
                if end >= range.end {
                    holes.next();
                }
                continue;
            }
        }

        let raw = &text[start..end];
        let name = match kind {
            _ if is_attribute_name => None,
            // a keyword is no name: a net can have the name of one (`\if `)
            TokenKind::SimpleIdent if !is_keyword(raw) => Some(raw),
            // "Neither the leading backslash character nor the terminating white space is
            // considered to be part of the identifier." (Verilog-AMS 2023, 2.8.1)
            TokenKind::EscapedIdent => Some(&raw[1..]),
            _ => None,
        };
        let root = rooted(i);
        if let Some(replacement) = name.filter(|_| !root).and_then(|name| scope.subst.get(name)) {
            out.push_str(&ended(replacement));
            continue;
        }

        // "The first name in a path name can also be the top of a hierarchy which starts
        // at the level where the path is being used." (Verilog-AMS 2023, 6.7): the name
        // of an instance of the module, or the name of the module itself. A name of the
        // module that an item has is that item (`scope.subst`, above), and the name of the
        // module that an instance of it has is that instance ([`Scope::own`]); behind
        // `$root` it is the module.
        let mut first = name
            .filter(|_| first_of_path(i))
            .and_then(|_| segment_at(i))
            .map(|(last, name)| (i, last, name));
        // a name that is also one of a named block: [`ElabCtx::write_paths`] refuses it
        if let Some(name) = name.filter(|name| first.is_some() && scope.ambiguous.contains(*name)) {
            let period = next_token(i + 1);
            if !root && spans.get(period).map(|span| span.2) == Some(TokenKind::Dot) {
                out.push(scope.mark);
                out.push_str(&scope.path.join(&PATH_NAME.to_string()));
                out.push(PATH_FROM);
                out.push_str(name);
                out.push(scope.mark);
                continue;
            }
        }
        if first.as_ref().map_or(false, |(_, _, name)| root || *name == scope.own()) {
            let period = next_token(i + 1);
            if spans.get(period).map(|span| span.2) != Some(TokenKind::Dot) {
                out.push_str(raw);
                continue;
            }
            // The items of an instance are items of the module that is being flattened:
            // a path that starts with the name of the module of the instance starts with
            // the name of that one.
            match scope.path.is_empty() {
                true => out.push_str(raw),
                false => out.push_str(&ended(&scope.top)),
            }
            let is_instance = |name: &Cow<str>| scope.instances.contains(&**name);
            let Some(behind) = name_behind(i).filter(|(_, _, name)| is_instance(name)) else {
                continue;
            };
            // the period, and what is written around it
            out.push_str(&text[end..spans[behind.0].0]);
            written = behind.0;
            first = Some(behind);
        }
        if let Some((_, end, name)) = first.filter(|(_, _, name)| scope.instances.contains(&**name))
        {
            let mut names = vec![name];
            let mut last = end;
            while let Some((_, end, name)) = name_behind(last) {
                names.push(name);
                last = end;
            }
            if names.len() > 1 {
                out.push(scope.mark);
                out.push_str(&scope.path.join(&PATH_NAME.to_string()));
                out.push(PATH_FROM);
                out.push_str(&names.join(&PATH_NAME.to_string()));
                out.push(scope.mark);
                written = last + 1;
                continue;
            }
        }
        if i >= written {
            out.push_str(raw);
        }
    }
    out
}

/// Where the tokens of a text are the names of attributes: "attribute_instance ::=
/// (* attr_spec { , attr_spec } *)", "attr_spec ::= attr_name [ = constant_expression ]",
/// "attr_name ::= identifier" (Verilog-AMS 2023, Syntax 2-4)
#[derive(Default)]
struct AttributeName {
    /// Inside of `(*` and `*)`
    inside: bool,
    /// The parentheses, brackets and braces that are open in the expression of an
    /// attribute: a comma between them is none of the list
    depth: u32,
    /// The next name is the name of an attribute
    expected: bool,
}

impl AttributeName {
    /// Whether the next token of the text, of the kind `kind`, is the name of an attribute
    fn is(&mut self, kind: TokenKind) -> bool {
        match kind {
            TokenKind::AttrOpenParen => {
                *self = AttributeName { inside: true, depth: 0, expected: true }
            }
            TokenKind::AttrCloseParen => *self = AttributeName::default(),
            _ if !self.inside || is_trivia(kind) => (),
            TokenKind::SimpleIdent | TokenKind::EscapedIdent if self.expected => {
                self.expected = false;
                return true;
            }
            TokenKind::Comma if self.depth == 0 => self.expected = true,
            _ => {
                match kind {
                    TokenKind::OpenParen | TokenKind::OpenBracket | TokenKind::OpenBrace => {
                        self.depth += 1
                    }
                    TokenKind::CloseParen | TokenKind::CloseBracket | TokenKind::CloseBrace => {
                        self.depth = self.depth.saturating_sub(1)
                    }
                    _ => (),
                }
                self.expected = false;
            }
        }
        false
    }
}

fn apply_rename(text: &str, scope: &Scope) -> String {
    render_with_holes(text, &[], scope)
}

/// The name of the port of `<port>`, as the item tree has it: without the backslash of an
/// escaped identifier
fn port_of_flow(flow: &ast::PortFlow) -> Option<String> {
    let port = flow.port()?.syntax().text().to_string();
    let port = port.trim();
    Some(port.strip_prefix('\\').unwrap_or(port).to_owned())
}

fn rel_range(base: TextSize, range: TextRange) -> Range<usize> {
    let base: u32 = base.into();
    let start: u32 = range.start().into();
    let end: u32 = range.end().into();
    (start - base) as usize..(end - base) as usize
}

/// Finds a bus (net or variable array) declared in `scope` named exactly
/// `text` (trimmed) with exactly `width` bits -- the "is this port/array
/// actual meant to be sliced" check described in this module's doc
/// comment. A plain scalar net is left alone, the same net for every
/// instance of the array; a bus of another width does not get here, as
/// `bind_port` refuses it.
fn find_matching_caller_bus<'a>(
    scope: &'a TreeModule,
    text: &str,
    width: usize,
) -> Option<&'a BusDecl> {
    let name = Name::resolve(text.trim());
    scope.buses.iter().chain(scope.var_arrays.iter()).find(|b| {
        b.base_name == name && {
            let (lo, hi) = b.min_max();
            (hi - lo + 1) as usize == width
        }
    })
}

/// Enumerate a range in its declared order, including descending ranges.
fn ordered_bits(first: i32, last: i32) -> impl Iterator<Item = i32> {
    let step = if first <= last { 1 } else { -1 };
    (0..=i64::from(first).abs_diff(i64::from(last)))
        .map(move |offset| (i64::from(first) + offset as i64 * step) as i32)
}

/// The bits that a part-select of a port connection names: its bus, and the first and
/// the last bit in the order that they are written. What a part of a bus is, and what is
/// said of one that is none, is the rule of [`BusPart`], which a terminal of a branch
/// follows as well.
fn part_select_bits(
    caller: &TreeModule,
    slice: &ast::PartSelectExpr,
) -> anyhow::Result<(String, i32, i32)> {
    let part = BusPart::new(slice).map_err(|why| anyhow::anyhow!("{why}"))?;
    part.bus(&caller.buses).map_err(|why| anyhow::anyhow!("{why}"))?;
    Ok((ended(&part.base), part.left, part.right))
}

/// The terminals of the declaration of a branch that can be a vector: a name (`a`), or a
/// part of what it names (`a[1:2]`, by the rule of [`BusPart`]). Each with its name, the
/// bounds of a part in the order that they are written, and its place in the text of the
/// declaration. With such a terminal that is a bus the branch is a vector branch
/// (Verilog-AMS 2023, 3.12); a bit of a bus (`a[1]`) is a net.
///
/// In the module of an instance a bus port stands for the nets that the instance connects
/// it to, and nothing can be written for its name: only its bits have a net each (see
/// [`find_bus_port_holes`]). A terminal that is a bus port, or a part of one, is written in
/// one of two ways, which [`ElabCtx::render_instance_content`] decides:
///
/// - In place: where its nets are bits of one bus of the module that has the instance, in
///   the order of that bus or against it, the terminal is that part of the bus (`p[0:2]`,
///   `r[2:0]`), from the net of its leftmost bit to that of its rightmost one. Element k of
///   a vector branch joins the k-th nets from the left of its terminals: it joins the nets
///   that the instance connects those bits to, and nothing else is written.
/// - Tied: with any other nets (a concatenation of other nets, bits of two buses, one net
///   at every bit) the port is a bus of the instance, each bit tied to its net by a
///   potential of zero, and the terminal is that bus (`x1__a`) or that part of it
///   (`x1__a[1:2]`). That is what a bus port with a bit whose flow is read is already. A
///   port that is left open is the bus of the instance without a tie.
fn vector_terminals(decl: &ast::BranchDecl) -> Vec<(Name, Option<(i32, i32)>, Range<usize>)> {
    let base = decl.syntax().text_range().start();
    let mut terminals = Vec::new();
    for terminal in decl.arg_list().into_iter().flat_map(|list| list.args()) {
        let text = terminal.syntax().text().to_string();
        let found = match &terminal {
            // a name with a path names nothing of the module (`x1.w`)
            ast::Expr::PathExpr(_) => terminal
                .as_path()
                .filter(|path| path.qualifier().is_none())
                .map(|_| (Name::resolve(text.trim()), None)),
            ast::Expr::PartSelectExpr(slice) => BusPart::new(slice)
                .ok()
                .and_then(|part| Some((part.name?, Some((part.left, part.right))))),
            _ => None,
        };
        if let Some((name, part)) = found {
            // without the white space around it
            let start = rel_range(base, terminal.syntax().text_range()).start
                + (text.len() - text.trim_start().len());
            terminals.push((name, part, start..start + text.trim().len()));
        }
    }
    terminals
}

/// What `name` is in `module`: `Some(None)` for a net and for a bus, `Some(Some(what))` for
/// what a port cannot be connected to, `None` for a name that the module does not declare.
fn declared(tree: &ItemTree, module: &TreeModule, name: &Name) -> Option<Option<&'static str>> {
    let is = |other: &Name| other == name;
    if module.nodes.iter().any(|node| is(&node.name))
        || module.buses.iter().any(|bus| is(&bus.base_name))
    {
        return Some(None);
    }
    if module.var_arrays.iter().any(|array| is(&array.base_name)) {
        return Some(Some("an array variable"));
    }
    // the items of a vector branch are its elements (`br[0]`): the name is in this list
    if module.vector_branches.iter().any(|vector| is(&vector.base_name)) {
        return Some(Some("a vector branch"));
    }
    module
        .items
        .iter()
        .find_map(|item| match *item {
            // an array parameter by its name: its elements are the items of the tree
            ModuleItem::Parameter(id)
                if is(&tree[id].name) || tree[id].declared_name().is_some_and(is) =>
            {
                Some("a parameter")
            }
            ModuleItem::AliasParameter(id) if is(&tree[id].name) => Some("an alias parameter"),
            ModuleItem::Variable(id) if is(&tree[id].name) => Some("a variable"),
            ModuleItem::Branch(id) if is(&tree[id].name) => Some("a branch"),
            ModuleItem::Function(id) if is(&tree[id].name) => Some("a function"),
            ModuleItem::NamedEvent(id) if is(&tree[id].name) => Some("a named event"),
            ModuleItem::Genvar(id) if is(&tree[id].name) => Some("a genvar"),
            // one of an array of instances has the name of the array with its index
            ModuleItem::Instantiation(id)
                if is(&tree[id].name)
                    || tree[id]
                        .name
                        .strip_prefix(&**name)
                        .is_some_and(|index| index.starts_with('[')) =>
            {
                Some("an instance")
            }
            ModuleItem::Scope(block) if tree.block_scope(block).name.as_ref().is_some_and(is) => {
                Some("a block")
            }
            _ => None,
        })
        .map(Some)
}

/// The names that `module` declares for itself, each with the kind of the item that has
/// it. A bit of a bus has no name of its own, nor has an element of a vector branch or of
/// an array parameter, and an instance is none: nothing has its name where the instances
/// are flattened.
fn declared_names(tree: &ItemTree, module: &TreeModule) -> Vec<(String, &'static str)> {
    let bits: HashSet<Name> = module
        .buses
        .iter()
        .chain(&module.var_arrays)
        .chain(&module.vector_branches)
        .flat_map(|bus| {
            let (lo, hi) = bus.min_max();
            (lo..=hi).map(move |bit| bus.bit_name(bit))
        })
        .collect();
    let mut names = Vec::new();
    for node in module.nodes.iter().filter(|node| !bits.contains(&node.name)) {
        names.push((node.name.to_string(), "net"));
    }
    names.extend(module.buses.iter().map(|bus| (bus.base_name.to_string(), "bus")));
    names.extend(
        module.var_arrays.iter().map(|array| (array.base_name.to_string(), "array variable")),
    );
    names.extend(
        module.vector_branches.iter().map(|vector| (vector.base_name.to_string(), "vector branch")),
    );
    for item in &module.items {
        let (name, kind) = match *item {
            // An array parameter is taken apart in the item tree like an array variable,
            // and has no list of its own there: it is named once, by its first element.
            // Before, its elements were named (`arr[0]`), which no token of the text is:
            // the array kept its name in the module that has the instance.
            ModuleItem::Parameter(id) => match (tree[id].declared_name(), &tree[id].elem) {
                (Some(name), None) => (name, "parameter"),
                (Some(name), Some(_)) => (name, "array parameter"),
                (None, _) => continue,
            },
            ModuleItem::AliasParameter(id) => (&tree[id].name, "alias parameter"),
            ModuleItem::Variable(id) => (&tree[id].name, "variable"),
            ModuleItem::Branch(id) => (&tree[id].name, "branch"),
            ModuleItem::Function(id) => (&tree[id].name, "function"),
            ModuleItem::NamedEvent(id) => (&tree[id].name, "named event"),
            ModuleItem::Genvar(id) => (&tree[id].name, "genvar"),
            ModuleItem::Scope(block) => match &tree.block_scope(block).name {
                Some(name) => (name, "block"),
                None => continue,
            },
            ModuleItem::Node(_) | ModuleItem::Instantiation(_) => continue,
        };
        if !bits.contains(name) {
            names.push((name.to_string(), kind));
        }
    }
    names
}

/// The elements of the array parameters and of the array variables of `module`, by the
/// names that the compiler knows them by (`arr[0]`), each with the kind of item that it is.
/// No token of the text of the module is such a name, and [`declared_names`] has none of
/// them. An escaped identifier is one (`\x1__arr[0] ` in the module that has the instance
/// `x1`): where the instances are flattened it would be the element, or declared twice at
/// a line of the flattened text.
fn element_names(tree: &ItemTree, module: &TreeModule) -> Vec<(String, &'static str)> {
    let names = module.items.iter().filter_map(|item| match *item {
        ModuleItem::Parameter(id) if tree[id].elem.is_some() => Some((&tree[id].name, "parameter")),
        ModuleItem::Variable(id) if tree[id].elem.is_some() => Some((&tree[id].name, "variable")),
        _ => None,
    });
    names.map(|(name, kind)| (name.to_string(), kind)).collect()
}

/// The names that the named blocks of `module` declare, at any depth (a block of a block,
/// the named block of a genvar loop), each with the item that has it as a message names
/// it: `variable 'x1__g' of block 'tb'`. With the elements of their arrays, as
/// [`element_names`] has those of the module. A path into an instance is written with the
/// name that its item has in the module (`x1.g` is `x1__g`, `x1.arr[0]` is `x1__arr[0]`):
/// inside a block that declares that name it was the item of the block, without a word.
/// The blocks of an analog function are none of them: a path is refused in a function.
fn block_names(tree: &ItemTree, module: &TreeModule) -> Vec<(String, String)> {
    let mut names = Vec::new();
    for item in &module.items {
        if let ModuleItem::Scope(block) = *item {
            block_scope_names(tree, block, &mut names);
        }
    }
    names
}

/// The names that the named block `block` declares, and those of the blocks in it
fn block_scope_names(
    tree: &ItemTree,
    block: AstId<ast::BlockStmt>,
    names: &mut Vec<(String, String)>,
) {
    let block = tree.block_scope(block);
    let of = block.name.as_ref().map_or(String::new(), |name| name.to_string());
    scope_names(tree, &format!("block '{of}'"), &block.scope_items, names)
}

/// The names that the scope `of` (`block 'tb'`, `function 'f'`) declares with `items`, and
/// those of the named blocks in it
fn scope_names(
    tree: &ItemTree,
    of: &str,
    items: &[BlockScopeItem],
    names: &mut Vec<(String, String)>,
) {
    let mut add = |name: &Name, kind: &str| {
        names.push((name.to_string(), format!("{kind} '{name}' of {of}")))
    };
    let mut blocks = Vec::new();
    for item in items {
        match *item {
            BlockScopeItem::Scope(inner) => {
                if let Some(name) = &tree.block_scope(inner).name {
                    add(name, "block");
                }
                blocks.push(inner);
            }
            BlockScopeItem::Parameter(id) => match (tree[id].declared_name(), &tree[id].elem) {
                (Some(name), None) => add(name, "parameter"),
                (name, _) => {
                    name.into_iter().for_each(|name| add(name, "array parameter"));
                    add(&tree[id].name, "parameter")
                }
            },
            BlockScopeItem::Variable(id) => {
                if let Some(elem) = tree[id].elem.as_ref().filter(|elem| elem.pos == 0) {
                    add(&elem.array, "array variable");
                }
                add(&tree[id].name, "variable")
            }
        }
    }
    blocks.into_iter().for_each(|inner| block_scope_names(tree, inner, names));
}

/// The names that the analog functions of `module` declare: their arguments, their
/// variables and their named blocks with what those declare, as [`block_names`] has those
/// of the named blocks of the module. An analog function sees the parameters and the
/// functions of its module, and nothing else of it.
fn function_names(tree: &ItemTree, module: &TreeModule) -> Vec<(String, String)> {
    let mut names = Vec::new();
    for item in &module.items {
        let ModuleItem::Function(id) = *item else { continue };
        let of = format!("function '{}'", tree[id].name);
        let mut items = Vec::new();
        for item in &tree[id].items {
            match *item {
                FunctionItem::Scope(block) => items.push(BlockScopeItem::Scope(block)),
                FunctionItem::Parameter(param) => items.push(BlockScopeItem::Parameter(param)),
                FunctionItem::Variable(var) => items.push(BlockScopeItem::Variable(var)),
                FunctionItem::FunctionArg(arg) => {
                    let name = &tree[id].args[arg].name;
                    names.push((name.to_string(), format!("argument '{name}' of {of}")))
                }
            }
        }
        scope_names(tree, &of, &items, &mut names);
    }
    names
}

/// What `name` is in `module` if it is no net of it, as a message: a port is connected to
/// "a simple net identifier" (Verilog-AMS 2023, 6.5.5). `None` for a net, for a bus and
/// for one of the nets that the module uses without a declaration (`implicit`).
fn not_a_net(
    tree: &ItemTree,
    module: &TreeModule,
    implicit: &BTreeSet<String>,
    text: &str,
) -> Option<String> {
    // `text` is the identifier as it is written
    let name = Name::resolve(text);
    match declared(tree, module, &name) {
        Some(None) => None,
        Some(Some(kind)) => {
            Some(format!("'{text}' is {kind} of module '{}', not a net", module.name))
        }
        None if implicit.contains(&*name) => None,
        // a name with a path in front of it
        None => Some(format!(
            "'{text}' is not a net of module '{}': a port is connected to a net of the \
             module that has the instance",
            module.name
        )),
    }
}

/// The names that the port connections of `module` use as a net and that the module does
/// not declare: "Nets can be used in structural descriptions without being declared. In
/// this case, the net's discipline and domain binding will be determined by discipline
/// resolution" (Verilog-AMS 2023, 3.6.5); "a signal appearing in the connection list of a
/// module instantiation need not appear in any port declaration or discipline
/// declaration" (6.5.7.2). Such a net is one net: a name with an index is none. Each
/// with the place of the first connection that names it.
fn implicit_nets(
    tree: &ItemTree,
    module: &TreeModule,
    module_ast: &ast::ModuleDecl,
) -> BTreeMap<String, TextRange> {
    fn names(expr: &ast::Expr, found: &mut BTreeMap<Name, TextRange>) {
        match expr {
            ast::Expr::PathExpr(_) => {
                let text = expr.syntax().text().to_string();
                // one identifier: a name with a path in front of it is no net of the module
                if let [(.., TokenKind::SimpleIdent | TokenKind::EscapedIdent)] =
                    token_spans(text.trim())[..]
                {
                    let name = Name::resolve(text.trim());
                    found.entry(name).or_insert_with(|| expr.syntax().text_range());
                }
            }
            ast::Expr::ArrayExpr(list) => match list.replication() {
                Some(replication) => {
                    for operand in replication.values().iter().flat_map(|values| values.exprs()) {
                        names(&operand, found);
                    }
                }
                None => {
                    for operand in list.exprs() {
                        names(&operand, found);
                    }
                }
            },
            _ => (),
        }
    }

    let mut found = BTreeMap::new();
    for item in module_ast.module_items() {
        let ast::ModuleItem::Instantiation(inst) = item else { continue };
        for unit in inst.instance_units() {
            for conn in unit.port_conns().iter().flat_map(|conns| conns.port_conns()) {
                if let Some(net) = conn.net() {
                    names(&net, &mut found);
                }
            }
        }
    }
    found.retain(|name, _| declared(tree, module, name).is_none());
    found.into_iter().map(|(name, range)| (name.to_string(), range)).collect()
}

/// A net that the port connections of a module use and that the module does not declare
/// is a net by the standard, and so is a name that is misspelled: the lint
/// `undeclared_net` says which nets these are.
struct UndeclaredNet<'a> {
    module: &'a TreeModule,
    net: &'a str,
    range: TextRange,
    parse: &'a Parse<SourceFile>,
    sm: &'a SourceMap,
}

impl Diagnostic for UndeclaredNet<'_> {
    fn lint(&self, _root_file: FileId, _db: &dyn BaseDB) -> Option<(Lint, LintSrc)> {
        Some((lints::builtin::undeclared_net, LintSrc::item(self.module.ast_id.into())))
    }

    fn build_report(&self, _root_file: FileId, _db: &dyn BaseDB) -> Report {
        let span = self.parse.to_file_span(self.range, self.sm);
        Report::warning()
            .with_message(format!(
                "net '{}' is not declared in module '{}'",
                self.net, self.module.name
            ))
            .with_labels(vec![Label {
                style: LabelStyle::Primary,
                file_id: span.file,
                range: span.range.into(),
                message: "a net of its own, of the discipline of the ports that it is connected to"
                    .to_owned(),
            }])
            .with_notes(vec![format!(
                "help: a name of a port connection that the module does not declare is a net \
                 of the module (Verilog-AMS 2023, 3.6.5), and so is a name that is misspelled; \
                 declare '{}' to say that it is meant",
                self.net
            )])
    }
}

/// The nets that the modules of `file` use without a declaration, as diagnostics of the
/// file as it was written
pub(crate) fn undeclared_nets(db: &CompilationDB, file: FileId, sink: &mut impl DiagnosticSink) {
    let tree = db.item_tree(file);
    let has_any_instantiation = tree
        .data
        .modules
        .iter()
        .any(|m| m.items.iter().any(|it| matches!(it, ModuleItem::Instantiation(_))));
    if !has_any_instantiation {
        return;
    }
    let ast_id_map = db.ast_id_map(file);
    let parse = db.parse(file);
    let sm = db.sourcemap(file);
    for module in tree.data.modules.iter() {
        let module_ast = ast_id_map.get(module.ast_id).to_node(parse.tree().syntax());
        for (net, range) in implicit_nets(&tree, module, &module_ast) {
            let diagnostic = UndeclaredNet { module, net: &net, range, parse: &parse, sm: &sm };
            sink.add_diagnostic(&diagnostic, file, db);
        }
    }
}

/// The pairs of disciplines of the file that are not compatible, by the rules of
/// Verilog-AMS 2023, 3.11.1, as the branches of a module are checked.
fn incompatible_disciplines(
    db: &CompilationDB,
    root_file: FileId,
    tree: &ItemTree,
) -> HashSet<(Name, Name)> {
    let def_map = db.def_map(root_file);
    let disciplines: Vec<(Name, DisciplineId)> = tree
        .data
        .disciplines
        .iter()
        .filter_map(|discipline| {
            let id = def_map.resolve_local_item_in_scope(def_map.root(), &discipline.name).ok()?;
            Some((discipline.name.clone(), id))
        })
        .collect();
    let mut pairs = HashSet::new();
    for (name1, id1) in &disciplines {
        for (name2, id2) in &disciplines {
            if !DisciplineTy::compatible(db, *id1, *id2) {
                pairs.insert((name1.clone(), name2.clone()));
            }
        }
    }
    pairs
}

/// What this pass knows of the natures of a discipline
struct Natures {
    /// The access function of the potential nature, and the nature at the end of the chain
    /// of its parents
    potential: Option<(Name, NatureId)>,
    /// The discipline has a flow nature
    flow: bool,
    /// The access function of the flow nature
    flow_access: Option<Name>,
}

/// The natures of the disciplines of the file
fn discipline_natures(
    db: &CompilationDB,
    root_file: FileId,
    tree: &ItemTree,
) -> HashMap<Name, Natures> {
    let def_map = db.def_map(root_file);
    tree.data
        .disciplines
        .iter()
        .filter_map(|discipline| {
            let id: DisciplineId =
                def_map.resolve_local_item_in_scope(def_map.root(), &discipline.name).ok()?;
            let info = db.discipline_info(id);
            let potential = info.potential.and_then(|nature| {
                let nature = db.nature_info(NatureKey::Decl(nature));
                Some((nature.access.clone()?, nature.base_nature?))
            });
            let flow_access =
                info.flow.and_then(|nature| db.nature_info(NatureKey::Decl(nature)).access.clone());
            let natures = Natures { potential, flow: info.flow.is_some(), flow_access };
            Some((discipline.name.clone(), natures))
        })
        .collect()
}

/// The bus of a bit-select whose index has no value as a constant integer: `bit_select_net`
/// leaves such a net as it was written
fn selected_bus(net: &str) -> Option<&str> {
    let mut tokens = token_spans(net).into_iter().filter(|(.., kind)| !is_trivia(*kind));
    let (start, end, TokenKind::SimpleIdent | TokenKind::EscapedIdent) = tokens.next()? else {
        return None;
    };
    matches!(tokens.next()?, (.., TokenKind::OpenBracket)).then(|| &net[start..end])
}

/// The net that a bit-select of a port connection names: "a scalar member of a vector net
/// or port declared within the module" (Verilog-AMS 2023, 6.5.5). The index is a constant
/// integer of a declaration ([`genvar_expr::eval_const`]), as the bounds of a part of a bus
/// are ([`BusPart`]), and the net is written as `bus[bit]`. An index that reads no name and
/// has no value (a real, `**`, a division by zero) is left as it stands: what is wrong with
/// it is said where the body is lowered.
fn bit_select_net(caller: &TreeModule, select: &ast::BitSelectExpr) -> anyhow::Result<String> {
    let text = select.syntax().text().to_string();
    let text = text.trim();
    let base = select.base().map(|base| base.syntax().text().to_string());
    let base = base.as_deref().unwrap_or_default().trim();
    let mut indices = select.indices();
    let (Some(index), None) = (indices.next(), indices.next()) else {
        anyhow::bail!(not_one_index(text));
    };
    let Some(bus) = caller.buses.iter().find(|bus| bus.base_name == Name::resolve(base)) else {
        anyhow::bail!("'{text}' does not name a bit of a bus");
    };
    match genvar_expr::eval_const(&index).ok() {
        Some(bit) if bus.contains_bit(bit) => Ok(format!("{}[{bit}]", ended(base))),
        Some(_) => anyhow::bail!("'{text}' is outside the declared range of '{base}'"),
        None => {
            // a parameter, a variable: the net of the port would depend on its value
            if has_a_name(&index) {
                anyhow::bail!(
                    "the index of '{text}' is not made of integer literals and integer \
                     operators: the bit that a port is connected to is known when the module \
                     is compiled"
                );
            }
            Ok(text.to_owned())
        }
    }
}

/// Whether `expr` reads a name: a parameter, a variable, a genvar. A parameter is a constant
/// and has its value when the simulation is set up; the nets of a port are known when the
/// module is compiled.
fn has_a_name(expr: &ast::Expr) -> bool {
    expr.syntax()
        .descendants_with_tokens()
        .filter_map(|it| it.into_token())
        .any(|token| token.kind() == SyntaxKind::IDENT)
}

/// More nets than any port has bits: a replication constant that was mistyped
const MAX_CONCATENATED_NETS: usize = 1 << 16;

/// What stands for the net of a port whose connection was refused (see
/// [`ElabCtx::raw_port_bindings`]). A net of a module can have this name: which ports were
/// refused is said by their names, and nothing is decided by the name of a net.
const REFUSED: &str = "refused";

/// The nets of the concatenation `whole` in a port connection, the leftmost first: "a
/// vector net formed as a result of the concatenation operator" (Verilog-AMS 2023,
/// 6.5.5). `expr` is the concatenation or one of its operands:
///
/// - a net, which is itself; a bus, which is its bits in the order of its range,
/// - a bit of a bus, a part-select in the order that it is written,
/// - a concatenation,
/// - a replication `{count{a, b}}`, "a joining together of that many copies of the
///   concatenation" (4.2.13). `replicated` is set then. "A replication with a zero
///   replication constant is considered to have a size of zero and is ignored."
///
/// Each net is written as `bind_port` writes it: a name, or `bus[bit]`.
fn concatenated_nets(
    tree: &ItemTree,
    caller: &TreeModule,
    implicit: &BTreeSet<String>,
    whole: &str,
    expr: &ast::Expr,
    nets: &mut Vec<String>,
    replicated: &mut bool,
) -> anyhow::Result<()> {
    let text = expr.syntax().text().to_string();
    let text = text.trim();
    let bus = |name: &str| caller.buses.iter().find(|bus| bus.base_name == Name::resolve(name));
    match expr {
        ast::Expr::ArrayExpr(list) => {
            // "It should not be confused with the assignment pattern '{ }" (4.2.13)
            if list.l_curly_arr_token().is_some() {
                // no quotes around it: it begins with one
                anyhow::bail!(
                    "{text} is an assignment pattern, not a concatenation: a port is \
                     connected to nets"
                );
            }
            let Some(replication) = list.replication() else {
                for operand in list.exprs() {
                    concatenated_nets(tree, caller, implicit, whole, &operand, nets, replicated)?;
                }
                return Ok(());
            };
            *replicated = true;
            // "a non-negative, non-x and non-z constant expression, called a replication
            // constant"
            let constant = replication.count();
            let count = constant
                .as_ref()
                .and_then(|constant| genvar_expr::eval_const(constant).ok())
                .and_then(|count| usize::try_from(count).ok())
                .ok_or_else(|| {
                    if constant.as_ref().map_or(false, has_a_name) {
                        anyhow::anyhow!(
                            "the replication constant of '{text}' is not made of integer \
                             literals and integer operators: the nets that a port is connected \
                             to are known when the module is compiled"
                        )
                    } else {
                        anyhow::anyhow!(
                            "the replication constant of '{text}' is not a constant integer of \
                             zero or more"
                        )
                    }
                })?;
            let mut copy = Vec::new();
            for operand in replication.values().iter().flat_map(|values| values.exprs()) {
                concatenated_nets(tree, caller, implicit, whole, &operand, &mut copy, replicated)?;
            }
            if count.saturating_mul(copy.len()) > MAX_CONCATENATED_NETS {
                anyhow::bail!("'{text}' has more than {MAX_CONCATENATED_NETS} nets");
            }
            for _ in 0..count {
                nets.extend(copy.iter().cloned());
            }
        }
        ast::Expr::PartSelectExpr(slice) => {
            let (base, first, last) = part_select_bits(caller, slice)?;
            nets.extend(ordered_bits(first, last).map(|bit| format!("{base}[{bit}]")));
        }
        ast::Expr::BitSelectExpr(select) => nets.push(bit_select_net(caller, select)?),
        ast::Expr::PathExpr(_) => match bus(text) {
            Some(bus) => {
                let base = ended(text);
                nets.extend(ordered_bits(bus.msb, bus.lsb).map(|bit| format!("{base}[{bit}]")))
            }
            None => match not_a_net(tree, caller, implicit, text) {
                Some(error) => anyhow::bail!(error),
                None => nets.push(ended(text)),
            },
        },
        _ => anyhow::bail!("'{text}' in the concatenation '{whole}' is not a net"),
    }
    if nets.len() > MAX_CONCATENATED_NETS {
        anyhow::bail!("'{whole}' has more than {MAX_CONCATENATED_NETS} nets");
    }
    Ok(())
}

/// Connects the port `port_name` of an instance of `target` to the concatenation `net`:
/// "a vector port can be connected to a vector net or concatenated net expression of the
/// matching width. In other words, the sizes of the ports and net need to match."
/// (Verilog-AMS 2023, 6.5.7.1). The leftmost net is the leftmost bit of the port.
fn bind_concatenation(
    tree: &ItemTree,
    target: &TreeModule,
    caller: &TreeModule,
    implicit: &BTreeSet<String>,
    port_name: &Name,
    net: &ast::Expr,
    array: bool,
) -> anyhow::Result<PortBinding> {
    let text = net.syntax().text().to_string();
    let text = text.trim();
    let target_bus = target.buses.iter().find(|b| &b.base_name == port_name);
    let mut nets = Vec::new();
    let mut replicated = false;
    concatenated_nets(tree, caller, implicit, text, net, &mut nets, &mut replicated)?;
    // "Such a replication shall appear only within a concatenation in which at least one
    // of the operands of the concatenation has a positive size."
    if nets.is_empty() {
        anyhow::bail!("the concatenation '{text}' has no net to connect to port '{port_name}'");
    }
    // "expressions containing replications shall not appear on the left-hand side of an
    // assignment and shall not be connected to output or inout ports" (4.2.13)
    if replicated {
        let node = target_bus.map_or_else(|| port_name.clone(), |bus| bus.bit_name(bus.msb));
        let node = target.nodes.iter().find(|it| it.is_port && it.name == node);
        if let Some((is_input, true)) = node.map(|node| node.direction(tree)) {
            anyhow::bail!(
                "'{text}' has a replication and cannot be connected to the {} port \
                 '{port_name}': a replication is connected to an input port only",
                if is_input { "inout" } else { "output" }
            );
        }
    }
    let count = match nets.len() {
        1 => "1 net".to_owned(),
        count => format!("{count} nets"),
    };
    match target_bus {
        Some(bus) => {
            let width = i64::from(bus.msb).abs_diff(i64::from(bus.lsb)) + 1;
            if width != nets.len() as u64 {
                anyhow::bail!(
                    "width mismatch connecting '{text}' ({count}) to bus port '{port_name}' \
                     ({width} bits)"
                );
            }
            Ok(PortBinding::Bus(ordered_bits(bus.msb, bus.lsb).zip(nets).collect()))
        }
        None if nets.len() == 1 => Ok(PortBinding::Scalar(nets.remove(0))),
        None => anyhow::bail!(
            "the concatenation '{text}' has {count} and cannot connect to scalar port \
             '{port_name}'{}",
            if array {
                " (a concatenation is not split over the instances of an array)"
            } else {
                ""
            }
        ),
    }
}

/// Bind bus ports to scalar identities before applying the caller's scope.
/// In particular `bus[2:3]` is two nodes, never a scalar string to broadcast.
/// `array`: the number of instances of the array of instances that the instance is one of.
///
/// "A scalar port can be connected to a scalar net and a vector port can be connected to a
/// vector net or concatenated net expression of the matching width. In other words, the
/// sizes of the ports and net need to match." (Verilog-AMS 2023, 6.5.7.1). A bus of one
/// bit is of the size of a net. At the scalar port of an array of instances a bus has one
/// bit for each instance (see [`ElabCtx::expand_instantiation`]).
#[allow(clippy::too_many_arguments)]
fn bind_port(
    result: &mut HashMap<Name, PortBinding>,
    tree: &ItemTree,
    target: &TreeModule,
    caller: &TreeModule,
    implicit: &BTreeSet<String>,
    port_name: &Name,
    net: &ast::Expr,
    array: Option<usize>,
) -> anyhow::Result<()> {
    let mut text = net.syntax().text().to_string();
    let target_bus = target.buses.iter().find(|b| &b.base_name == port_name);
    let selected = match net {
        ast::Expr::ArrayExpr(_) => {
            let array = array.is_some();
            let binding =
                bind_concatenation(tree, target, caller, implicit, port_name, net, array)?;
            result.insert(port_name.clone(), binding);
            return Ok(());
        }
        ast::Expr::PartSelectExpr(slice) => Some(part_select_bits(caller, slice)?),
        ast::Expr::PathExpr(_) => {
            match caller.buses.iter().find(|b| b.base_name == Name::resolve(text.trim())) {
                Some(bus) => Some((ended(&text), bus.msb, bus.lsb)),
                None => match not_a_net(tree, caller, implicit, text.trim()) {
                    Some(error) => anyhow::bail!(error),
                    None => None,
                },
            }
        }
        ast::Expr::BitSelectExpr(select) => {
            text = bit_select_net(caller, select)?;
            None
        }
        // "An expression can be used for supplying a value to a module input port if it
        // is a digital port." (6.3)
        _ => anyhow::bail!(
            "'{}' is not a net: a port is connected to a net, to a bit or a part of a bus, \
             or to a concatenation of these",
            text.trim()
        ),
    };
    let text = text.trim().to_owned();
    let Some(bus) = target_bus else {
        if let Some((base, first, last)) = selected {
            let bits = i64::from(first).abs_diff(i64::from(last)) + 1;
            // An explicit multi-bit slice is not scalar.
            if let ast::Expr::PartSelectExpr(_) = net {
                if bits != 1 {
                    anyhow::bail!("bus slice '{text}' cannot connect to scalar port '{port_name}'");
                }
                result.insert(port_name.clone(), PortBinding::Scalar(format!("{base}[{first}]")));
                return Ok(());
            }
            match array {
                // one bit for each instance: expand_instantiation takes the bit of each
                Some(instances) if instances as u64 == bits => (),
                Some(instances) => anyhow::bail!(
                    "the bus '{text}' has {bits} bit{} and cannot connect to scalar port \
                     '{port_name}' of {instances} instance{}: a bus at a scalar port of an \
                     array of instances has one bit for each instance",
                    if bits == 1 { "" } else { "s" },
                    if instances == 1 { "" } else { "s" },
                ),
                None if bits == 1 => {
                    let bit = PortBinding::Scalar(format!("{base}[{first}]"));
                    result.insert(port_name.clone(), bit);
                    return Ok(());
                }
                None => anyhow::bail!(
                    "the bus '{text}' has {bits} bits and cannot connect to scalar port \
                     '{port_name}'"
                ),
            }
        }
        result.insert(port_name.clone(), PortBinding::Scalar(ended(&text)));
        return Ok(());
    };
    let width = i64::from(bus.msb).abs_diff(i64::from(bus.lsb)) + 1;
    let Some((base, first, last)) = selected else {
        // A net is not tied to every bit of a bus port: the sizes need to match.
        if width != 1 {
            anyhow::bail!(
                "width mismatch connecting '{text}' (1 net) to bus port '{port_name}' ({width} \
                 bits)"
            );
        }
        let net = ended(&text);
        result.insert(port_name.clone(), PortBinding::Bus(BTreeMap::from([(bus.msb, net)])));
        return Ok(());
    };
    let nets = i64::from(first).abs_diff(i64::from(last)) + 1;
    if width != nets {
        anyhow::bail!(
            "width mismatch connecting '{text}' ({nets} net{}) to bus port '{port_name}' \
             ({width} bit{})",
            if nets == 1 { "" } else { "s" },
            if width == 1 { "" } else { "s" },
        );
    }
    let bits = ordered_bits(bus.msb, bus.lsb)
        .zip(ordered_bits(first, last))
        .map(|(formal, actual)| (formal, format!("{base}[{actual}]")))
        .collect();
    result.insert(port_name.clone(), PortBinding::Bus(bits));
    Ok(())
}

/// Runs `apply_rename` over every raw (unrenamed) text held in a
/// `PortBinding`/plain-`String` map, producing the fully-resolved form the
/// callee expects to receive (see `render_with_holes`'s "resolve, then
/// recurse" doc comment).
fn resolve_port_bindings(
    raw: HashMap<Name, PortBinding>,
    scope: &Scope,
) -> HashMap<Name, PortBinding> {
    raw.into_iter()
        .map(|(k, v)| {
            let v = match v {
                PortBinding::Scalar(text) => PortBinding::Scalar(apply_rename(&text, scope)),
                PortBinding::Bus(bits) => PortBinding::Bus(
                    bits.into_iter().map(|(bit, text)| (bit, apply_rename(&text, scope))).collect(),
                ),
            };
            (k, v)
        })
        .collect()
}

impl ElabCtx<'_> {
    fn module_ast(&self, ast_id: AstId<ast::ModuleDecl>) -> ast::ModuleDecl {
        self.ast_id_map.get(ast_id).to_node(self.parse.tree().syntax())
    }

    /// Resolves an instantiation's port-connection list against the target
    /// module's declared ports, returning *raw, un-renamed* source text
    /// (the caller is responsible for running it through its own `Scope`
    /// before handing it further down -- see `resolve_port_bindings`). With them, the
    /// ports that get a net of the instance, and the ports whose connection was refused.
    fn raw_port_bindings(
        &mut self,
        caller_id: ItemTreeId<TreeModule>,
        caller: &TreeModule,
        target: &TreeModule,
        target_ast: &ast::ModuleDecl,
        unit: &ast::InstanceUnit,
    ) -> (HashMap<Name, PortBinding>, HashSet<Name>, HashSet<Name>) {
        let mut result = HashMap::new();
        // the ports that get a net of the instance: see `check_disciplines`
        let mut own_nets = HashSet::new();
        // the ports whose connection is refused
        let mut refused = HashSet::new();
        let Some(port_conns) = unit.port_conns() else { return (result, own_nets, refused) };
        let conns: Vec<_> = port_conns.port_conns().collect();
        // in the order of the header: see `ast::ModuleDecl::header_port_names`
        let port_names = target_ast.header_port_names();

        // the number of instances of an array of instances
        let array = unit.width().map(|range| {
            fold_width_range(&range)
                .map_or(1, |(msb, lsb)| i64::from(msb).abs_diff(i64::from(lsb)) as usize + 1)
        });
        let implicit: BTreeSet<String> = self
            .implicit
            .get(&caller_id)
            .map(|nets| nets.keys().cloned().collect())
            .unwrap_or_default();
        let mut pairs: Vec<(Name, ast::Expr)> = Vec::new();
        if conns.iter().all(|c| c.name().is_none()) {
            for (name, conn) in port_names.iter().zip(conns.iter()) {
                if let Some(net) = conn.net() {
                    pairs.push((name.clone(), net));
                }
            }
        } else {
            for conn in &conns {
                if let (Some(name), Some(net)) = (conn.name(), conn.net()) {
                    pairs.push((name.as_name(), net));
                }
            }
        }
        for (name, net) in pairs {
            let tree = self.tree;
            let bound = bind_port(&mut result, tree, target, caller, &implicit, &name, &net, array)
                .and_then(|()| match result.get(&name) {
                    Some(binding) => {
                        self.check_disciplines(caller_id, caller, target, &name, binding)
                    }
                    None => Ok(false),
                });
            match bound {
                Ok(true) => {
                    own_nets.insert(name);
                }
                Ok(false) => (),
                Err(error) => {
                    // once: a module is flattened for each of its instances, and by itself
                    let error = (Some(net.syntax().text_range()), error.to_string());
                    if !self.errors.contains(&error) {
                        self.errors.push(error);
                    }
                    // The port is not one that is left open: nothing more is said about
                    // it. The text that is made with this net is not compiled.
                    let net = REFUSED.to_owned();
                    let binding = match target.buses.iter().find(|bus| bus.base_name == name) {
                        Some(bus) => PortBinding::Bus(
                            ordered_bits(bus.msb, bus.lsb).map(|bit| (bit, net.clone())).collect(),
                        ),
                        None => PortBinding::Scalar(net),
                    };
                    refused.insert(name.clone());
                    result.insert(name, binding);
                }
            }
        }
        (result, own_nets, refused)
    }

    /// The disciplines of a port and of the nets that it is connected to. "It shall be an
    /// error to connect incompatible continuous disciplines together." (Verilog-AMS 2023,
    /// 7.4.3; the rules are those of 3.11.1.)
    ///
    /// A net that the module does not declare gets the discipline of the ports that it is
    /// connected to: "If all the nets are of the same discipline, no rule is needed; that
    /// discipline becomes the resolved discipline of the net." (7.4.1). For ports of
    /// several disciplines the standard has the connect statement with resolveto, which
    /// this compiler does not read.
    ///
    /// It returns whether the port gets a net of the instance. "As a result of port
    /// connections of analog nets, a single node may be bound to a number of nets of
    /// different disciplines. If a node is bound only to disciplines which have potential
    /// nature only, current contributions to that node are not legal." (1.3.4): at a node
    /// that is also bound to a port of a discipline with a flow, the flows that the module
    /// of the port contributes are legal. In the flattened text the statements of that
    /// module are written with the nets of the module that has the instance, and one of a
    /// discipline without a flow (`voltage v1; leaf x1(a, v1);`) is no net for
    /// `I(a, v1) <+`. A port of a discipline with a potential and a flow, at a net of a
    /// discipline with a potential of the same nature and no flow, is therefore a net of
    /// the instance, declared with the discipline of the port, and a potential of zero
    /// ties it to the net: the two are collapsed into one node. A flow that the module
    /// with the instance contributes to its own net stays what it is, an error.
    fn check_disciplines(
        &mut self,
        caller_id: ItemTreeId<TreeModule>,
        caller: &TreeModule,
        target: &TreeModule,
        port_name: &Name,
        binding: &PortBinding,
    ) -> anyhow::Result<bool> {
        let tree = self.tree;
        let discipline_of = |module: &TreeModule, name: Name| {
            module.nodes.iter().find(|it| it.name == name).and_then(|it| it.discipline(tree))
        };
        let pairs: Vec<(Name, &String)> = match binding {
            PortBinding::Scalar(net) => vec![(port_name.clone(), net)],
            PortBinding::Bus(bits) => {
                bits.iter().map(|(bit, net)| (bus_bit_name(port_name, *bit), net)).collect()
            }
        };
        let mut own_net = false;
        for (port, net) in pairs {
            let Some(of_port) = discipline_of(target, port.clone()) else { continue };
            // as it is written in the source: without the white space of `ended`
            let net = net.trim();
            let implicit = self
                .implicit
                .get_mut(&caller_id)
                .and_then(|nets| nets.get_mut(&*Name::resolve(net)));
            if let Some(found) = implicit {
                match found {
                    Some(discipline) if *discipline != of_port => anyhow::bail!(
                        "'{net}' is not declared in module '{}', and the ports that it is \
                         connected to have the disciplines '{discipline}' and '{of_port}': \
                         which of them the net gets is said by a connect statement with \
                         resolveto, and this compiler reads none. Declare the net",
                        caller.name
                    ),
                    Some(_) => (),
                    None => *found = Some(of_port),
                }
                continue;
            }
            // a bus at the scalar port of an array of instances: its bits have one discipline
            // and a bit whose index has no value as a constant integer
            let of_net = discipline_of(caller, node_name(net)).or_else(|| {
                let bus = Name::resolve(selected_bus(net).unwrap_or(net));
                let bus = caller.buses.iter().find(|it| it.base_name == bus)?;
                discipline_of(caller, bus.bit_name(bus.msb))
            });
            let Some(of_net) = of_net else { continue };
            if self.incompatible.contains(&(of_net.clone(), of_port.clone())) {
                anyhow::bail!(
                    "'{net}' has the discipline '{of_net}' and port '{port}' of module '{}' the \
                     discipline '{of_port}': the two are not compatible",
                    target.name
                );
            }
            if let (Some(of_port), Some(of_net)) =
                (self.natures.get(&of_port), self.natures.get(&of_net))
            {
                let nature = |natures: &Natures| natures.potential.as_ref().map(|it| it.1);
                own_net |= of_port.flow
                    && !of_net.flow
                    && nature(of_port).is_some()
                    && nature(of_port) == nature(of_net);
            }
        }
        Ok(own_net)
    }

    /// The discipline of a port that gets a net of the instance, and the access function of
    /// its potential: see `check_disciplines`
    fn port_net(&self, own_nets: &HashSet<Name>, port: &Name, node: &Node) -> Option<[String; 2]> {
        if !own_nets.contains(port) {
            return None;
        }
        self.potential_of(node)
    }

    /// The discipline of a net, and the access function of its potential
    fn potential_of(&self, node: &Node) -> Option<[String; 2]> {
        let discipline = node.discipline(self.tree)?;
        let (access, _) = self.natures.get(&discipline)?.potential.as_ref()?;
        Some([ident(&discipline), ident(access)])
    }

    /// The discipline of a port that is declared ground, and the access function of its
    /// potential.
    ///
    /// "Any net of continuous discipline can be declared to be ground. In this case, the
    /// node associated with the net shall be the global reference node in the circuit. This
    /// [...] can be used to bind a port of an instantiated module to the reference node."
    /// (Verilog-AMS 2023, 1.3.1.1) Such a port gets a net of the instance that is declared
    /// ground, and the net that the port is connected to is tied to it: it is the reference
    /// node as well.
    fn ground_port(&self, node: &Node) -> Option<[String; 2]> {
        if !node.is_gnd(self.tree) {
            return None;
        }
        let discipline = node.discipline(self.tree)?;
        let (access, _) = self.natures.get(&discipline)?.potential.as_ref()?;
        Some([ident(&discipline), ident(access)])
    }

    /// The declarations of the nets that `module` uses without one, with the names that
    /// they have in an instance whose names begin with `prefix`
    fn implicit_declarations(&self, module: ItemTreeId<TreeModule>, prefix: &str) -> String {
        let mut out = String::new();
        for (name, discipline) in self.implicit.get(&module).into_iter().flatten() {
            if let Some(discipline) = discipline {
                out.push_str(&format!("{discipline} {};\n", ident(&format!("{prefix}{name}"))));
            }
        }
        out
    }

    /// Same as `raw_port_bindings` but for `#(...)` parameter overrides: each value as it is
    /// written, with its place in the file.
    fn resolve_param_bindings(
        &self,
        target: &TreeModule,
        overrides: Option<ast::ParamOverrides>,
    ) -> HashMap<Name, (String, usize)> {
        let mut result = HashMap::new();
        let Some(overrides) = overrides else { return result };
        let assigns: Vec<_> = overrides.param_assigns().collect();
        // without the local parameters: they are not counted in an assignment by order and
        // not set by one by name (Verilog-AMS 2023, 6.3.2 and 3.4.5), which is an error
        // that the collection of the names reports (`DefDiagnostic::LocalInstanceParam`).
        // An array is one parameter: it takes one place by order, and its value is the
        // assignment pattern that is the default value of its declaration in the instance
        // (the collection of the names holds the pattern against the size of the array,
        // `DefDiagnostic::InstanceParamValue`).
        let param_names: Vec<Name> = target
            .items
            .iter()
            .filter_map(|it| match it {
                ModuleItem::Parameter(p) if !self.tree[*p].is_local => {
                    self.tree[*p].declared_name().cloned()
                }
                _ => None,
            })
            .collect();

        // An alias "allows an alternate name to be used when overriding module parameter
        // values" (Verilog-AMS 2023, 3.4.7)
        let aliased = |name: Name| -> Name {
            target
                .items
                .iter()
                .find_map(|it| match it {
                    ModuleItem::AliasParameter(alias) if self.tree[*alias].name == name => {
                        self.tree[*alias].src.as_ref().and_then(|src| src.segments.last().cloned())
                    }
                    _ => None,
                })
                .unwrap_or(name)
        };

        let written = |val: ast::Expr| {
            let text = val.syntax().text().to_string();
            let front = text.len() - text.trim_start().len();
            (ended(&text), usize::from(val.syntax().text_range().start()) + front)
        };
        if assigns.iter().all(|a| a.dot_token().is_none()) {
            for (name, assign) in param_names.iter().zip(assigns.iter()) {
                if let Some(val) = assign.val() {
                    result.insert(name.clone(), written(val));
                }
            }
        } else {
            for assign in &assigns {
                // a name without a value: "in this case the parameter retains its default
                // value" (6.3.3), and nothing is assigned to it
                if let (Some(name), Some(val)) = (assign.name(), assign.val()) {
                    let name = aliased(name.as_name());
                    if param_names.contains(&name) {
                        result.insert(name, written(val));
                    }
                }
            }
        }
        result
    }

    /// Builds the "flatten this module's own declarations, in order,
    /// expanding any nested instantiations" text shared by both top-level
    /// modules (`scope` empty, so nothing is renamed and nothing is
    /// overridden -- everything just passes through) and inlined instances
    /// (`scope` maps every locally-declared name to its prefixed/bound
    /// form).
    fn render_items(
        &mut self,
        target_id: ItemTreeId<TreeModule>,
        scope: &Scope,
        param_binding: &HashMap<Name, String>,
        port_names: &HashSet<Name>,
        prefix: &str,
    ) -> String {
        let target_ast = self.module_ast(self.tree[target_id].ast_id);
        let mut out = String::new();
        // the instantiations of the module, each by its place in `out`
        let mut instantiations = Vec::new();

        for item in target_ast.module_items() {
            match item {
                // A body port-direction declaration (`inout p, n;`) only
                // ever names ports; when inlining an instance its ports are
                // bound to already-declared outer identities (or a fresh
                // internal net), so re-declaring them as ports here would
                // collide with that outer declaration -- drop entirely.
                ast::ModuleItem::BodyPortDecl(_) if !port_names.is_empty() => continue,
                ast::ModuleItem::Instantiation(nested) => instantiations.push((out.len(), nested)),
                ast::ModuleItem::ParamDecl(decl) => {
                    let base = decl.syntax().text_range().start();
                    let text = decl.syntax().text().to_string();
                    let mut holes = Vec::new();
                    for param in decl.paras() {
                        let (Some(name), Some(default)) = (param.name(), param.default()) else {
                            continue;
                        };
                        if let Some(bound) = param_binding.get(&name.as_name()) {
                            holes.push((
                                rel_range(base, default.syntax().text_range()),
                                bound.clone(),
                            ));
                        }
                    }
                    // a name of a block in what is left of it: its default, its range
                    holes.extend(scope.inner_holes(&text, usize::from(base)));
                    out.push_str(&render_with_holes(&text, &holes, scope));
                }
                // A net/discipline declaration (`electrical p, n;`, or a
                // vectored `electrical [3:0] p, bus;`) may name a mix of
                // ports and ordinary internal nets/buses (both share this
                // syntax); same reasoning as `BodyPortDecl` above, but only
                // the port *names* need dropping from the list, not
                // necessarily the whole statement -- a bus-typed port is
                // dropped exactly like a scalar one (it's fully handled by
                // `render_instance_content`'s per-bit port binding; its own
                // `[msb:lsb]` declaration would just redeclare an identity
                // that already belongs to an outer/bound net).
                ast::ModuleItem::NetDecl(decl) if !port_names.is_empty() => {
                    let kept: Vec<String> = decl
                        .names()
                        .filter_map(|n| {
                            let name = n.as_name();
                            if port_names.contains(&name) {
                                None
                            } else {
                                let key = name.to_string();
                                Some(scope.subst.get(&key).cloned().unwrap_or_else(|| ident(&key)))
                            }
                        })
                        .collect();
                    if !kept.is_empty() {
                        let discipline = decl
                            .discipline()
                            .map(|d| format!("{} ", d.syntax().text()))
                            .unwrap_or_default();
                        // `ground g0;`: the declaration has no discipline, and without
                        // its net type nothing is left of it but the names
                        let net_type = decl
                            .net_type_token()
                            .map(|t| format!("{} ", t.text()))
                            .unwrap_or_default();
                        let width = decl
                            .width()
                            .map(|w| format!("{} ", w.syntax().text()))
                            .unwrap_or_default();
                        out.push_str(&format!("{discipline}{net_type}{width}{};", kept.join(", ")));
                    }
                }
                // A branch that is declared for a port whose flow is read is the branch
                // that ties the net of the port to what it is connected to: its names are
                // written as the name of that one (see `find_port_flow_holes`). The
                // elements of one that is declared for a bus port are the branches that
                // tie the bits whose flow is read (see `port_element_flows`).
                ast::ModuleItem::BranchDecl(decl)
                    if decl.names().any(|name| {
                        scope.port_branches.contains_key(&name.as_name().to_string())
                    }) => {}
                // A terminal of a vector branch that is a bus port of the instance, or a
                // part of one: the part of the bus that its nets are, or the bus of the
                // instance that is tied to them (see `vector_terminals`).
                ast::ModuleItem::BranchDecl(decl) if !scope.vector_terminals.is_empty() => {
                    let holes: Vec<_> = vector_terminals(&decl)
                        .into_iter()
                        .filter_map(|(port, part, place)| {
                            Some((place, scope.vector_terminals.get(&(port, part))?.clone()))
                        })
                        .collect();
                    out.push_str(&render_with_holes(
                        &decl.syntax().text().to_string(),
                        &holes,
                        scope,
                    ));
                }
                other => {
                    let base = usize::from(other.syntax().text_range().start());
                    let text = other.syntax().text().to_string();
                    let mut holes = scope.inner_holes(&text, base);
                    self.mark_level_names(&other, &text, scope, &mut holes);
                    out.push_str(&render_with_holes(&text, &holes, scope));
                }
            }
            out.push('\n');
        }
        // The items of the instances are written once the other items of the module are,
        // each in its place: a path in one of those that reads an element of the branch
        // of a bus port of an instance (`I(x1.po[1])`) says which bits of that port are
        // behind a branch, wherever in the module it is written.
        self.note_path_elements(&out);
        let mut flat = String::with_capacity(out.len());
        let mut written = 0;
        for (place, nested) in instantiations {
            flat.push_str(&out[written..place]);
            flat.push_str(&self.expand_instantiation(target_id, &nested, scope, prefix));
            written = place;
        }
        flat.push_str(&out[written..]);
        flat
    }

    /// Notes what the paths of `text` select with an integer as its index (`x1.po[1]`), for
    /// the instances that are written behind it. `text` is what [`render_with_holes`] makes
    /// of the items of a module, with its paths marked (see [`PATH_NAME`]).
    ///
    /// An element of the branch of a bus port of an instance that a path reads is read
    /// as it is where the module of the instance reads it (`I(po[1])`): "Potential and
    /// flow access for named and unnamed branches (including port branches) can be done
    /// hierarchically." (Verilog-AMS 2023, 6.7.1) Its bit of the port is behind a branch
    /// then, whose flow the path is (see [`ElabCtx::flat_port_element`]). The branch of a
    /// port that is one net is behind one by its declaration alone.
    fn note_path_elements(&mut self, text: &str) {
        let mut pieces = text.split(self.mark).skip(1);
        while let (Some(mark), Some(behind)) = (pieces.next(), pieces.next()) {
            let Some((from, names)) = mark.split_once(PATH_FROM) else { continue };
            let Some((index, _)) = literal_index(behind) else { continue };
            let mut at: Vec<&str> = from.split(PATH_NAME).filter(|name| !name.is_empty()).collect();
            at.extend(names.split(PATH_NAME));
            let Some(item) = at.pop() else { continue };
            let at = at.into_iter().map(str::to_owned).collect();
            self.path_elements.entry(at).or_default().insert((item.to_owned(), index));
        }
    }

    /// Expands one instantiation statement (all of its comma-separated
    /// `InstanceUnit`s, each possibly further expanded into several array
    /// elements) into final, ready-to-splice text. `parent_id` is the
    /// module the instantiation statement itself lives in -- needed both
    /// to resolve its own `buses`/`var_arrays` for the port-slicing
    /// heuristic (see this module's doc comment) and, for an instance
    /// array, to additionally slice a matching-width bus port actual
    /// per array element rather than broadcasting it to every element.
    fn expand_instantiation(
        &mut self,
        parent_id: ItemTreeId<TreeModule>,
        inst: &ast::Instantiation,
        scope: &Scope,
        prefix: &str,
    ) -> String {
        let Some(module_name) = inst.module().map(|n| n.as_name()) else { return String::new() };
        let Some(&target_id) = self.by_name.get(&module_name) else { return String::new() };
        let target = self.tree[target_id].clone();
        let target_ast = self.module_ast(target.ast_id);
        let parent = self.tree[parent_id].clone();
        self.check_transition_time(target_id, &target_ast);
        self.check_port_flows_of_instance(&target, &target_ast, &parent, inst);

        let param_raw = self.resolve_param_bindings(&target, inst.param_overrides());
        // a value is a text of the module that has the instantiation, as its statements are
        let value = |(text, at): (String, usize)| {
            render_with_holes(&text, &scope.inner_holes(&text, at), scope)
        };
        let param_binding: HashMap<Name, String> =
            param_raw.into_iter().map(|(k, v)| (k, value(v))).collect();
        self.check_parameter_paths(inst, &param_binding);

        let mut out = String::new();
        for unit in inst.instance_units() {
            let Some(unit_name) = unit.name() else { continue };
            let base_name = unit_name.as_name();

            let (port_raw, own_nets, refused) =
                self.raw_port_bindings(parent_id, &parent, &target, &target_ast, &unit);

            let indices: Vec<Option<i32>> = match unit.width().and_then(|r| fold_width_range(&r)) {
                Some((msb, lsb)) => {
                    let (lo, hi) = if msb <= lsb { (msb, lsb) } else { (lsb, msb) };
                    (lo..=hi).map(Some).collect()
                }
                None => vec![None],
            };

            for (elem_pos, idx) in indices.iter().enumerate() {
                // For an instance array, a *scalar* port bound to a bare
                // identifier naming a matching-width bus in the parent's
                // scope is sliced per array element (`p[elem_pos]`)
                // instead of broadcasting the same connection to every
                // element -- the array-equivalent of `bind_port`'s
                // per-bit slicing. Bus-typed ports (already resolved as
                // `PortBinding::Bus`) are left as-is; combining a bus port
                // with an instance array simultaneously is out of scope.
                let mut port_raw_elem = port_raw.clone();
                if unit.width().is_some() {
                    for (port_name, binding) in port_raw.iter() {
                        let PortBinding::Scalar(text) = binding else { continue };
                        if let Some(caller_bus) =
                            find_matching_caller_bus(&parent, text, indices.len())
                        {
                            let (caller_lo, _) = caller_bus.min_max();
                            let bit = caller_lo + elem_pos as i32;
                            port_raw_elem.insert(
                                port_name.clone(),
                                PortBinding::Scalar(format!("{text}[{bit}]")),
                            );
                        }
                    }
                }
                let port_binding = resolve_port_bindings(port_raw_elem, scope);

                let child_prefix = match idx {
                    // `x[-1:0]`: the names of the instance with the index -1 start with
                    // `x_m1__`, as a minus sign is no part of a name
                    Some(i) if *i < 0 => format!("{prefix}{base_name}_m{}__", i.unsigned_abs()),
                    Some(i) => format!("{prefix}{base_name}_{i}__"),
                    None => format!("{prefix}{base_name}__"),
                };
                if self.path.is_empty() {
                    self.at = Some(unit.syntax().text_range());
                    self.at_instantiation = Some(inst.syntax().text_range());
                    self.reported.clear();
                }
                self.path.push(match idx {
                    Some(i) => format!("{base_name}[{i}]"),
                    None => base_name.to_string(),
                });
                out.push_str(&self.render_instance_content(
                    target_id,
                    &child_prefix,
                    &port_binding,
                    &own_nets,
                    &refused,
                    &param_binding,
                ));
                self.path.pop();
                out.push('\n');
            }
        }
        out
    }

    /// "the default rise and fall times for a transition filter are derived from the
    /// transition_time value of the directive which immediately precedes the transition
    /// filter" (Verilog-AMS 2023, 10.3). The filters of an instantiated module become
    /// filters of the module that has the instance, which follows one directive: a module
    /// that follows another time is refused if it has a filter that can get that time.
    /// "The port access function accesses the flow into a port of a module." (Verilog-AMS
    /// 2023, 5.4.3) The flow into a port of an instance is what the branches of that
    /// instance take from the net that the port is connected to. In the module that is
    /// being flattened those branches are at that net beside its other branches, so such
    /// a port is a net of the instance behind a branch of its own, whose flow is the flow
    /// into the port (see [`find_port_flow_holes`]). That is done for a port that is one
    /// net whose discipline has a potential, and that the module does not declare ground.
    /// A module that reads the flow of anything else between `<` and `>` is refused as the
    /// module of an instance.
    fn check_port_flows_of_instance(
        &mut self,
        target: &TreeModule,
        target_ast: &ast::ModuleDecl,
        parent: &TreeModule,
        inst: &ast::Instantiation,
    ) {
        for flow in target_ast.syntax().descendants().filter_map(ast::PortFlow::cast) {
            let port = port_of_flow(&flow).unwrap_or_default();
            // The branch into the port has a potential of zero, which is written with the
            // access function of the potential of the port; for a bit of a bus port
            // (`<d[1]>`) it is the same for every bit. (A file with an error is not
            // flattened: a bus port without an index and a port with one that is no bus
            // do not come here.)
            let bus = target.buses.iter().find(|bus| *bus.base_name == *port);
            let name = bus.map_or(Name::resolve(&port), |bus| bus.bit_name(bus.msb));
            let net = target.nodes.iter().find(|node| node.is_port && node.name == name);
            let what = match net {
                // The reference node keeps no balance of what flows into it: the flow of
                // the branch into such a port is all that the net which it is connected
                // to carries to the reference node, and not what the instance takes.
                Some(node) if node.is_gnd(self.tree) => "which that module declares ground",
                Some(node) if self.potential_of(node).is_some() => continue,
                _ => "which is no port of it that is one net with a potential",
            };
            let error = format!(
                "module '{}' has the flow into '{port}' (<{port}>), {what}, and module '{}' \
                 has an instance of it: such a flow is not supported in an instance",
                target.name, parent.name,
            );
            if !self.errors.iter().any(|(_, said)| *said == error) {
                self.errors.push((Some(inst.syntax().text_range()), error));
            }
        }
    }

    /// The flow into a port of an instance by a path (`I(<x1.p>)`). "For a port probe
    /// function call, the nature attribute identifier must be the access function name for
    /// the flow nature associated with the port, and the port reference many not use
    /// hierarchical specifications, i.e., it must be a declared port of the module in which
    /// the port access function is used." (Verilog-AMS 2023, 5.5.1)
    fn check_port_flow_paths(&mut self, module_ast: &ast::ModuleDecl) {
        for flow in module_ast.syntax().descendants().filter_map(ast::PortFlow::cast) {
            let Some(port) = flow.port() else { continue };
            if port.qualifier().is_none() {
                continue;
            }
            let error = format!(
                "the flow into the port of an instance ('{}'): a port access function has a \
                 port of the module that it is in",
                flow.syntax().text(),
            );
            self.errors.push((Some(flow.syntax().text_range()), error));
        }
    }

    fn check_transition_time(
        &mut self,
        target_id: ItemTreeId<TreeModule>,
        target_ast: &ast::ModuleDecl,
    ) {
        let Some(top_id) = self.top else { return };
        let (time, top_time) = (self.transition_times[&target_id], self.transition_times[&top_id]);
        let text = target_ast.syntax().text().to_string();
        if time == top_time || !has_filter_of_the_default_transition(&text) {
            return;
        }
        let said = |time: Option<f64>| match time {
            Some(time) => format!("`default_transition {time:?}"),
            None => "no `default_transition".to_owned(),
        };
        let error = format!(
            "module '{}' has a transition filter without a rise time and follows {}; module \
             '{}', which has an instance of it, follows {}: put both modules behind the same \
             `default_transition, or write the rise time of the transition filters of '{}' as \
             a positive number",
            self.tree[target_id].name,
            said(time),
            self.tree[top_id].name,
            said(top_time),
            self.tree[target_id].name,
        );
        if !self.errors.iter().any(|(_, said)| *said == error) {
            self.errors.push((None, error));
        }
    }

    /// Renders one instance's flattened body: a `Scope` covering every
    /// name the target module itself declares (ports bound to the caller's
    /// net, or a fresh internal net if left open; everything else
    /// prefixed) plus any fresh open-port net declarations, followed by
    /// the target's own (recursively expanded) items. The ports `own_nets` are
    /// nets of the instance that a potential of zero ties to what they are
    /// connected to (see `check_disciplines`). The ports `refused` are those whose
    /// connection was refused (see `raw_port_bindings`): no nets, and nothing more is
    /// said about them.
    /// The item `name` (a `kind`: `net`) of the instance that is being written has the
    /// name `prefix` + `name` in the module that is being flattened. "Each node in the
    /// hierarchical name tree is treated as a separate scope with respect to identifiers"
    /// (Verilog-AMS 2023, 6.7), and the items of all instances are items of one module
    /// here: an item of that module can have the name, or an item of another instance
    /// (`x_0__mid`: of `x[0]` and of `x_0`). That is said at the instantiation, once for
    /// what has the name.
    ///
    /// Two items of instances that are both in one instance of the module that is being
    /// flattened are two items of the module of that instance. It is said where that
    /// module is flattened, which every module of the file is.
    fn claim(&mut self, target: &TreeModule, prefix: &str, name: &str, kind: &str) {
        let flat = format!("{prefix}{name}");
        let by_function = matches!(kind, "parameter" | "array parameter" | "function");
        self.held_inside(target, &flat, &format!("{kind} '{name}'"), by_function);
        let Some(other) = self.names.get(&flat) else {
            let origin = Origin {
                item: format!("{kind} '{name}'"),
                path: self.path.clone(),
                module: target.name.to_string(),
            };
            self.names.insert(flat, origin);
            return;
        };
        if !other.path.is_empty() && other.path.first() == self.path.first() {
            return;
        }
        let other_owner = other.owner();
        if self.reported.insert(other_owner.clone()) {
            let advice = if other.path.is_empty() {
                "rename the instance or that item of the module"
            } else {
                "rename one of the two instances"
            };
            let error = format!(
                "{kind} '{name}' of instance '{}' (module '{}') and {} of {other_owner} both \
                 have the name '{flat}' where the instances are flattened: {advice}",
                self.path.join("."),
                target.name,
                other.item,
            );
            self.errors.push((self.at, error));
        }
    }

    /// The item `item` of the instance that is being written gets the name `flat` in the
    /// module that is being flattened, and its text is written with that name. A name of
    /// an INNER SCOPE of the module of that instance, or of the module of an instance
    /// around it, can be that name (`real x1__g;` in a named block of the module of `x1`,
    /// beside its parameter `g`; `real x1__y__g;` in a block of the module of `x1`, which
    /// reads `y.g`): inside that scope it was the item of the scope, without a word (707 S
    /// where the text says 702 S). A named block sees every name around it. An analog
    /// function sees the parameters and the functions of its module (`by_function`) and no
    /// item of an instance of its module: a path is refused in a function. That is said
    /// at the instantiation, once for the module that declares the scope.
    fn held_inside(&mut self, target: &TreeModule, flat: &str, item: &str, by_function: bool) {
        let last = self.inner.len().saturating_sub(1);
        let found = self.inner.iter().enumerate().find_map(|(depth, inner)| {
            let of_function = inner.functions.get(flat).filter(|_| by_function && depth == last);
            Some((inner.blocks.get(flat).or(of_function)?.clone(), inner.module.clone()))
        });
        let Some((other, module)) = found else { return };
        if self.reported.insert(format!("a scope of module '{module}'")) {
            let error = format!(
                "{item} of instance '{}' (module '{}') and {other} of module '{module}' both have \
                 the name '{flat}' where the instances are flattened: rename the instance or that \
                 item of the module",
                self.path.join("."),
                target.name,
            );
            self.errors.push((self.at, error));
        }
    }

    /// The inner scopes of `module`: its named blocks at any depth, and its analog functions
    /// with their blocks
    fn inner_scopes(&self, module: &TreeModule) -> Vec<InnerScope> {
        let mut scopes = Vec::new();
        let block = |item: &ModuleItem| match *item {
            ModuleItem::Scope(block) => Some(BlockScopeItem::Scope(block)),
            _ => None,
        };
        let blocks: Vec<_> = module.items.iter().filter_map(block).collect();
        self.inner_scope(TextRange::default(), None, false, &blocks, HashSet::new(), &mut scopes);
        // the module itself is none
        scopes.pop();
        for item in &module.items {
            let ModuleItem::Function(id) = *item else { continue };
            let function = &self.tree[id];
            let names = function.args.iter().map(|arg| arg.name.to_string()).collect();
            let items: Vec<_> = function
                .items
                .iter()
                .filter_map(|item| match *item {
                    FunctionItem::Scope(block) => Some(BlockScopeItem::Scope(block)),
                    FunctionItem::Parameter(param) => Some(BlockScopeItem::Parameter(param)),
                    FunctionItem::Variable(var) => Some(BlockScopeItem::Variable(var)),
                    FunctionItem::FunctionArg(_) => None,
                })
                .collect();
            let range = self.ast_id_map.get(function.ast_id).range();
            self.inner_scope(range, None, true, &items, names, &mut scopes);
        }
        scopes
    }

    /// Adds the scope at `range` (the block `block`, or a function), which declares `items`
    /// and `names`, to `scopes`, behind the blocks in it
    fn inner_scope(
        &self,
        range: TextRange,
        block: Option<&Name>,
        in_function: bool,
        items: &[BlockScopeItem],
        mut names: HashSet<String>,
        scopes: &mut Vec<InnerScope>,
    ) {
        for item in items {
            let name = match *item {
                BlockScopeItem::Scope(inner) => {
                    let scope = self.tree.block_scope(inner);
                    let name = scope.name.as_ref();
                    let range = self.ast_id_map.get(inner).range();
                    let items = &scope.scope_items;
                    self.inner_scope(range, name, in_function, items, HashSet::new(), scopes);
                    name
                }
                BlockScopeItem::Parameter(id) => self.tree[id].declared_name(),
                BlockScopeItem::Variable(id) => match &self.tree[id].elem {
                    Some(elem) => Some(&elem.array).filter(|_| elem.pos == 0),
                    None => Some(&self.tree[id].name),
                },
            };
            names.extend(name.map(|name| name.to_string()));
        }
        let range = usize::from(range.start())..usize::from(range.end());
        let block = block.map(|name| name.to_string());
        scopes.push(InnerScope { range, block, in_function, names });
    }

    /// Gives the names of the inner scopes of the module `target` their new names
    /// (`scope.inner_names`), where its text is written with `scope`: as the text of an
    /// instance with `prefix` and the port connections `port_binding`, or as the module
    /// that is being flattened, whose nets are `nets`.
    ///
    /// Inside a scope that declares a name the word is that name. The text is written with
    /// words that the module does not have: the net at a port where the port stands, the
    /// name of the module that is being flattened where a path starts with the name of the
    /// module (`leaf.g`), and the net that a path to a port of an instance leads to
    /// (`y.p`). A name of a scope around such a word that is spelled like it was that word:
    /// the net was the variable of the block, an error at a line of the flattened text.
    /// And a block cannot have a name of its own that is the name of a bus of its module
    /// (`'w' requires a bit-select [i]`), which every bus of the module that is being
    /// flattened is to the blocks of its instances. Such a name is written with the name
    /// of the instance in front of it and [`ElabCtx::tag`] behind it (`x1__a__h0`), which
    /// makes it a name that nothing else has: no identifier of the file ends so, and no
    /// name that an item of an instance gets. No text is refused for it.
    fn name_inner_scopes(
        &self,
        target: &TreeModule,
        prefix: &str,
        port_binding: &HashMap<Name, PortBinding>,
        mut nets: Vec<String>,
        scope: &mut Scope,
    ) {
        if scope.inner.is_empty() {
            return;
        }
        let module_ast = self.module_ast(target.ast_id);
        let text = module_ast.syntax().text().to_string();
        let base = usize::from(module_ast.syntax().text_range().start());
        // the names that `nets` are written with
        let words = |nets: Vec<&String>| -> Vec<String> {
            let names = nets.into_iter().flat_map(|net| names_in(net, 0, "", &[]));
            names.map(|(_, name, ..)| name.to_owned()).collect()
        };
        fn at_port(binding: &PortBinding) -> Vec<&String> {
            match binding {
                PortBinding::Scalar(net) => vec![net],
                PortBinding::Bus(bits) => bits.values().collect(),
            }
        }
        nets.extend(words(port_binding.values().flat_map(at_port).collect()));
        // one of an array of instances has its index in its name
        let is_instance = |name: &str| {
            scope.instances.iter().any(|instance| instance.split('[').next() == Some(name))
        };
        // the names that get a new name
        let mut new = BTreeSet::new();
        for (place, name, is_inner, next) in names_in(&text, base, scope.own(), &scope.inner) {
            let path = next == Some(TokenKind::Dot);
            let index = next == Some(TokenKind::OpenBracket);
            let written = match port_binding.get(&Name::resolve(name)) {
                _ if is_inner => continue,
                Some(binding) => words(at_port(binding)),
                None if path && name == scope.own() => words(vec![&scope.top]),
                None if is_instance(name) && (path || index) => nets.clone(),
                None => continue,
            };
            let at = base + place.start;
            for inner in scope.inner.iter().filter(|inner| inner.range.contains(&at)) {
                new.extend(written.iter().filter(|word| inner.names.contains(*word)).cloned());
            }
        }
        // a bus of an instance that is written behind this one has no name yet: its name
        // ends with two underscores and the name that the bus has in its module
        let buses = self.tree.data.modules.iter().flat_map(|module| &module.buses);
        let buses: Vec<&Name> = buses.map(|bus| &bus.base_name).collect();
        let is_bus = |name: &&String| {
            let of_instance =
                |bus: &&Name| name.strip_suffix(&***bus).is_some_and(|front| front.ends_with("__"));
            self.names.get(*name).is_some_and(|other| other.item.starts_with("bus "))
                || (!prefix.is_empty() && buses.iter().any(of_instance))
        };
        for inner in scope.inner.iter().filter(|inner| !inner.in_function) {
            new.extend(inner.names.iter().filter(is_bus).cloned());
        }
        for name in new {
            // a name that the module has itself is written with the name of that item
            // wherever it stands
            if scope.subst.contains_key(&name) && !scope.connected.contains_key(&name) {
                continue;
            }
            let flat = ident(&format!("{prefix}{name}__{}", self.tag));
            scope.inner_names.insert(name, flat);
        }
    }

    /// The name of the net of a port of an instance that is left open: `open__` and
    /// `port`, the name of the port, behind the names of the instances. The module of the
    /// instance can have an item of that name (a net `open__q` and a port `q`), and so can
    /// what is written into the module that is being flattened already: the name is then
    /// one with underscores at its end that nothing has.
    fn open_net(
        &mut self,
        target_id: ItemTreeId<TreeModule>,
        target: &TreeModule,
        prefix: &str,
        port: &str,
    ) -> String {
        let own = format!("open__{}", port.replace(['[', ']'], "_"));
        self.made_name(target_id, target, prefix, own, format!("net of the open port '{port}'"))
    }

    /// A name that is made for `item` of an instance: `own` behind the names of the
    /// instances, with underscores at its end until neither the module of the instance has
    /// an item of that name nor the module that is being flattened
    fn made_name(
        &mut self,
        target_id: ItemTreeId<TreeModule>,
        target: &TreeModule,
        prefix: &str,
        mut own: String,
        item: String,
    ) -> String {
        loop {
            let in_module = declared(self.tree, target, &Name::resolve(&own)).is_some()
                || self.implicit.get(&target_id).is_some_and(|nets| nets.contains_key(&own));
            if !in_module && !self.names.contains_key(&format!("{prefix}{own}")) {
                break;
            }
            own.push('_');
        }
        self.held_inside(target, &format!("{prefix}{own}"), &item, false);
        let origin = Origin { item, path: self.path.clone(), module: target.name.to_string() };
        self.names.insert(format!("{prefix}{own}"), origin);
        ident(&format!("{prefix}{own}"))
    }

    /// The name of the branch that leads into a port of an instance whose flow the module
    /// of the instance reads (see [`find_port_flow_holes`]): `flow__` and the name of the
    /// port behind the names of the instances, as [`open_net`](Self::open_net) names the
    /// net of a port that is left open.
    ///
    /// For a bit of a bus port the index follows, behind `__`: `flow__d__1`, and
    /// `flow__d__m1` for the bit -1, since a minus is no part of a name.
    fn flow_branch(
        &mut self,
        target_id: ItemTreeId<TreeModule>,
        target: &TreeModule,
        prefix: &str,
        port: &str,
        bit: Option<i32>,
    ) -> String {
        let (own, item) = match bit {
            None => (format!("flow__{port}"), format!("the port '{port}'")),
            Some(bit) => {
                let sign = if bit < 0 { "m" } else { "" };
                let own = format!("flow__{port}__{sign}{}", bit.unsigned_abs());
                (own, format!("the bit '{port}[{bit}]'"))
            }
        };
        self.made_name(target_id, target, prefix, own, format!("branch of the flow into {item}"))
    }

    fn render_instance_content(
        &mut self,
        target_id: ItemTreeId<TreeModule>,
        prefix: &str,
        port_binding: &HashMap<Name, PortBinding>,
        own_nets: &HashSet<Name>,
        refused: &HashSet<Name>,
        param_binding: &HashMap<Name, String>,
    ) -> String {
        let target = self.tree[target_id].clone();
        // The names of the inner scopes of the module, see `held_inside`. One that the
        // module has itself is none of them: it is written with the name of that item of
        // the module wherever it stands.
        let declared = declared_names(self.tree, &target);
        let implicit = self.implicit.get(&target_id).into_iter().flat_map(|nets| nets.keys());
        let own: HashSet<&str> =
            declared.iter().map(|(name, _)| name).chain(implicit).map(String::as_str).collect();
        let inner = |names: Vec<(String, String)>| {
            let mut inner = HashMap::new();
            for (name, item) in names.into_iter().filter(|(name, _)| !own.contains(&**name)) {
                inner.entry(name).or_insert(item);
            }
            inner
        };
        let inner = InnerNames {
            module: target.name.to_string(),
            blocks: inner(block_names(self.tree, &target)),
            functions: inner(function_names(self.tree, &target)),
        };
        self.inner.push(inner);
        let mut scope = Scope { mark: self.mark, ..Scope::default() };
        scope.inner = self.inner_scopes(&target);
        scope.given = param_binding.keys().map(|param| param.to_string()).collect();
        // and so is an alias of such a parameter: "if the parameter was overridden"
        // (Verilog-AMS 2023, 9.19), under whichever of its names
        for item in &target.items {
            let ModuleItem::AliasParameter(alias) = *item else { continue };
            let of = self.tree[alias].src.as_ref().and_then(|src| src.segments.last());
            if of.is_some_and(|of| param_binding.contains_key(of)) {
                scope.given.insert(self.tree[alias].name.to_string());
            }
        }
        let mut extra_decls = Vec::new();
        // the ports whose flow the module reads, and the branches that it declares for
        // them: see `find_port_flow_holes`
        let target_ast = self.module_ast(target.ast_id);
        let flow_ports: HashSet<String> = target_ast
            .syntax()
            .descendants()
            .filter_map(ast::PortFlow::cast)
            .filter_map(|flow| port_of_flow(&flow))
            .collect();
        // The nets whose nature the module reads (`a.potential.abstol`, Verilog-AMS 2023,
        // 5.5.3). The attribute is that of the discipline of the net, and a port is written
        // as what it is connected to, which can be of another discipline: such a port is a
        // net of the instance too, declared with its discipline and tied to its net.
        let nature = |path: ast::Path| match &hir_def::Path::resolve(path)?.segments[..] {
            [net, slot, _] if *slot == kw::potential || *slot == kw::flow => Some(net.clone()),
            _ => None,
        };
        let paths = target_ast.syntax().descendants().filter_map(ast::Path::cast);
        let natures: HashSet<Name> = paths.filter_map(nature).collect();
        // The bits of a bus port whose flow it reads (`I(<d[1]>)`), by the name of the
        // bus: `None` for all of them, where an index is no integer literal and has its
        // value where the body is lowered
        let mut flow_bits: HashMap<String, Option<BTreeSet<i32>>> = HashMap::new();
        for flow in target_ast.syntax().descendants().filter_map(ast::PortFlow::cast) {
            let Some(port) = port_of_flow(&flow) else { continue };
            let mut indices = flow.indices();
            let Some(index) = indices.next() else { continue };
            let index = index.syntax().text().to_string();
            let tokens: Vec<&str> = token_spans(&index)
                .into_iter()
                .filter(|span| !is_trivia(span.2))
                .map(|(start, end, _)| &index[start..end])
                .collect();
            let bit: Option<i32> = match tokens[..] {
                [literal] => literal.parse().ok(),
                ["-", literal] => literal.parse::<i32>().ok().map(|bit| -bit),
                _ => None,
            };
            let bits = flow_bits.entry(port).or_insert_with(|| Some(BTreeSet::new()));
            match (bit, indices.next()) {
                (Some(bit), None) => {
                    if let Some(bits) = bits {
                        bits.insert(bit);
                    }
                }
                _ => *bits = None,
            }
        }
        for item in target_ast.module_items() {
            let ast::ModuleItem::BranchDecl(decl) = item else { continue };
            let flow = decl.syntax().descendants().find_map(ast::PortFlow::cast);
            let Some(port) = flow.and_then(|flow| port_of_flow(&flow)) else { continue };
            // a bus port has the discipline of its bits
            let bus = target.buses.iter().find(|bus| *bus.base_name == *port);
            let net = bus.map_or_else(|| Name::resolve(&port), |bus| bus.bit_name(bus.msb));
            let node = target.nodes.iter().find(|node| node.is_port && node.name == net);
            let access = node
                .and_then(|node| node.discipline(self.tree))
                .and_then(|discipline| self.natures.get(&discipline)?.flow_access.clone())
                .map(|access| access.to_string());
            for name in decl.names() {
                let name = name.as_name();
                scope.port_branches.insert(name.to_string(), (port.clone(), access.clone()));
                // The branch of a bus port is a vector branch: the element at a place of
                // its range, from the left, is the branch of the bit at that place of the
                // range of the port.
                let vector = target.vector_branches.iter().find(|vector| vector.base_name == name);
                if let (Some(bus), Some(vector)) = (bus, vector) {
                    let elements = ordered_bits(vector.msb, vector.lsb);
                    let elements = elements.zip(ordered_bits(bus.msb, bus.lsb)).collect();
                    scope.port_elements.insert(name, elements);
                }
            }
        }
        // The flow of an element of such a branch (`I(pd[1])`) is the flow into the bit of
        // that element: the bit is read as it is with `I(<d[bit]>)`, and so is every bit
        // where the index of an element is no integer literal.
        if !scope.port_elements.is_empty() {
            let text = target_ast.syntax().text().to_string();
            for flow in port_element_flows(&text, &target.name, &scope) {
                let branch = &flow.select.port;
                let Some((port, _)) = scope.port_branches.get(&**branch) else { continue };
                let bits = flow_bits.entry(port.clone()).or_insert_with(|| Some(BTreeSet::new()));
                match (flow.select.literal, bits) {
                    (Some(element), Some(bits)) => {
                        bits.extend(scope.port_elements[branch].get(&element));
                    }
                    (Some(_), None) => (),
                    (None, bits) => *bits = None,
                }
            }
            // An element that a path reads from a module around the instance is read as
            // well (see `note_path_elements`). Not at a port that is left open: no flow
            // enters there, and the path is refused.
            for (branch, element) in self.path_elements.get(&self.path).into_iter().flatten() {
                let Some((port, _)) = scope.port_branches.get(branch) else { continue };
                let elements = scope.port_elements.get(&Name::resolve(branch));
                let Some(bit) = elements.and_then(|elements| elements.get(element)) else {
                    continue;
                };
                if !port_binding.contains_key(&Name::resolve(port)) {
                    continue;
                }
                let bits = flow_bits.entry(port.clone()).or_insert_with(|| Some(BTreeSet::new()));
                if let Some(bits) = bits {
                    bits.insert(*bit);
                }
            }
        }
        // NOTE: a vectored port's bits beyond the first are appended to
        // `nodes` wherever their `[msb:lsb]` clause is declared in the
        // module body (see `ast::ModuleDecl::header_port_names`), so `nodes`
        // is *not* cleanly partitioned into "first `num_ports` entries are
        // ports"; `node.is_port` (set correctly on every bit) is the only
        // reliable per-node test. `port_names` holds *base* names (a bus
        // port's `p[2]` node contributes `p`, matching what `decl.names()`
        // yields for the source-level `electrical [1:0] p;` declaration,
        // and what a bus's own `BusDecl::base_name` is) so every "is this
        // name a port" check below compares at the same granularity.
        // The bus that a node is a bit of. The name of a net that is no bit of a bus can
        // have a bracket too (`\a[0] `).
        let bus_of: HashMap<Name, Name> = target
            .buses
            .iter()
            .flat_map(|bus| {
                let (lo, hi) = bus.min_max();
                (lo..=hi).map(move |bit| (bus.bit_name(bit), bus.base_name.clone()))
            })
            .collect();
        let port_names: HashSet<Name> = target
            .nodes
            .iter()
            .filter(|n| n.is_port)
            .map(|n| bus_of.get(&n.name).unwrap_or(&n.name).clone())
            .collect();

        for port in &port_names {
            scope.connected.insert(port.to_string(), port_binding.contains_key(port));
        }

        // The terminals of the vector branches of the module, by the name that each is or
        // is a part of: the bounds of a part, and the first name of its declaration. What
        // is written for one that is a bus port is decided with the nets of that port,
        // below (see `vector_terminals`).
        let mut terminals: HashMap<Name, Vec<(Option<(i32, i32)>, Name)>> = HashMap::new();
        if !target.vector_branches.is_empty() {
            for item in target_ast.module_items() {
                let ast::ModuleItem::BranchDecl(decl) = item else { continue };
                let Some(branch) = decl.names().next() else { continue };
                for (name, part, _) in vector_terminals(&decl) {
                    terminals.entry(name).or_default().push((part, branch.as_name()));
                }
            }
        }

        for node in target.nodes.iter() {
            if !node.is_port {
                if !bus_of.contains_key(&node.name) {
                    // internal bus/array bits are renamed via their base name
                    // below (`buses`/`var_arrays`); only insert a direct entry
                    // here for genuinely scalar internal nets.
                    scope
                        .subst
                        .insert(node.name.to_string(), ident(&format!("{prefix}{}", node.name)));
                    self.claim(&target, prefix, &node.name, "net");
                }
                continue;
            }
            // A bus port's bits are grouped by base name below (in one
            // `scope.bus_ports` entry per base), so only scalar ports are
            // handled per-node here.
            if bus_of.contains_key(&node.name) {
                continue;
            }
            let ground = self.ground_port(node);
            // A port whose flow the module reads is a net of the instance too. The branch
            // that ties it to what it is connected to leads into the instance and has a
            // name: its flow is the flow into the port.
            let read = flow_ports.contains(&*node.name);
            let nature = natures.contains(&node.name);
            let bound = match port_binding.get(&node.name) {
                Some(PortBinding::Scalar(text)) => {
                    let own = ground
                        .clone()
                        .or_else(|| self.port_net(own_nets, &node.name, node))
                        .or_else(|| self.potential_of(node).filter(|_| read || nature));
                    match own {
                        Some([discipline, access]) => {
                            let net = ident(&format!("{prefix}{}", node.name));
                            self.claim(&target, prefix, &node.name, "net");
                            self.port_nets.push(format!("{discipline} {net};"));
                            if ground.is_some() {
                                self.port_nets.push(format!("ground {net};"));
                            }
                            if read {
                                let tie =
                                    self.flow_branch(target_id, &target, prefix, &node.name, None);
                                self.port_nets.push(format!("branch ({text}, {net}) {tie};"));
                                self.port_nets.push(format!("analog {access}({tie}) <+ 0;"));
                                scope.port_flows.insert(node.name.to_string(), Some(tie));
                                scope.port_outside.insert(node.name.to_string(), text.clone());
                            } else {
                                self.port_nets
                                    .push(format!("analog {access}({net}, {text}) <+ 0;"));
                            }
                            net
                        }
                        None => text.clone(),
                    }
                }
                // left open: the port is the reference node, and nothing else is at it
                _ if ground.is_some() => {
                    let [discipline, _] = ground.unwrap();
                    let net = ident(&format!("{prefix}{}", node.name));
                    self.claim(&target, prefix, &node.name, "net");
                    self.port_nets.push(format!("{discipline} {net};"));
                    self.port_nets.push(format!("ground {net};"));
                    net
                }
                _ => {
                    // left open: no flow enters at the port
                    if read {
                        scope.port_flows.insert(node.name.to_string(), None);
                    }
                    let fresh = self.open_net(target_id, &target, prefix, &node.name);
                    let discipline = node
                        .discipline(self.tree)
                        .map(|d| d.to_string())
                        .unwrap_or_else(|| "electrical".to_owned());
                    extra_decls.push(format!("{discipline} {fresh};"));
                    self.open_nets.insert(fresh.clone());
                    fresh
                }
            };
            scope.subst.insert(node.name.to_string(), bound);
        }

        // Bus ports: one `scope.bus_ports` entry per base name, filling in
        // a fresh net (declaring it) for any bit left unbound.
        for bus in target.buses.iter().chain(target.var_arrays.iter()) {
            if !port_names.contains(&bus.base_name) {
                continue;
            }
            if scope.bus_ports.contains_key(&bus.base_name) {
                continue;
            }
            let (lo, hi) = bus.min_max();
            let bound_bits = match port_binding.get(&bus.base_name) {
                Some(PortBinding::Bus(bits)) => bits.clone(),
                _ => BTreeMap::new(),
            };
            let mut bits = BTreeMap::new();
            // the bus is a bus of the instance, and each of its bits is tied to its net
            let first = target.nodes.iter().find(|node| node.name == bus.bit_name(bus.msb));
            // a bus port that is declared ground: every bit of it is the reference node
            let ground = first.and_then(|node| self.ground_port(node));
            // A bus port with a bit whose flow the module reads is a bus of the instance
            // too. The branch that ties such a bit to what it is connected to leads into
            // the instance and has a name: its flow is the flow into the bit.
            let read = flow_bits.get(&*bus.base_name);
            let is_read = |bit: i32| {
                read.map_or(false, |bits| match bits {
                    Some(bits) => bits.contains(&bit),
                    None => true,
                })
            };
            let read_or_nature = read.is_some() || natures.contains(&bus.base_name);
            let own = ground
                .clone()
                .or_else(|| first.and_then(|node| self.port_net(own_nets, &bus.base_name, node)))
                .or_else(|| {
                    first.and_then(|node| self.potential_of(node)).filter(|_| read_or_nature)
                });
            // The terminals of vector branches that are this port, or a part of it (see
            // `vector_terminals`). In place: the part of one bus that the nets of the
            // terminal are, in the order of that bus or against it.
            let at_port = terminals.get(&bus.base_name).map_or(&[][..], |at_port| &at_port[..]);
            let in_place = |part: Option<(i32, i32)>| {
                let (left, right) = part.unwrap_or((bus.msb, bus.lsb));
                let nets: Option<BTreeMap<i32, String>> = ordered_bits(left, right)
                    .map(|bit| Some((bit, bound_bits.get(&bit)?.clone())))
                    .collect();
                ByIndex::new(&nets?)?.part(left, right)
            };
            // A port that is a bus of the instance for one of the reasons above has its
            // terminals at that bus. So has one with a terminal whose nets are no part of
            // one bus: that is one more reason for the port to be a bus of the instance.
            let at_instance = own.is_some();
            let tied = at_port.iter().find(|(part, _)| in_place(*part).is_none());
            let own = own.or_else(|| {
                let node = first.filter(|_| tied.is_some())?;
                self.potential_of(node).or_else(|| {
                    // left open: nothing is tied, and no access function is written
                    let discipline =
                        node.discipline(self.tree).filter(|_| bound_bits.is_empty())?;
                    Some([ident(&discipline), String::new()])
                })
            });
            // The tie is a potential of zero: a port of a discipline without a potential
            // cannot be tied. (A connection that was refused is no connection to nets:
            // what is wrong with it has been said.)
            let refused = refused.contains(&bus.base_name);
            if let (Some((_, branch)), None, false) = (tied, &own, refused) {
                let head = format!(
                    "module '{}' has the vector branch '{branch}' at its bus port '{}', whose \
                     discipline has no potential, and the instance ",
                    target.name, bus.base_name,
                );
                // once for an array of instances
                if self.untied.insert((self.at, head.clone())) {
                    let top = self.top.map_or(String::new(), |top| self.tree[top].name.to_string());
                    let error = format!(
                        "{head}'{}' of module '{top}' connects that port to nets that are not a \
                         part of one bus: such a port cannot be tied to its nets",
                        self.path.join("."),
                    );
                    self.errors.push((self.at_instantiation, error));
                }
            }
            for (part, _) in at_port {
                let text = in_place(*part).filter(|_| !at_instance).unwrap_or_else(|| {
                    let net = ident(&format!("{prefix}{}", bus.base_name));
                    match part {
                        Some((left, right)) => format!("{net}[{left}:{right}]"),
                        None => net,
                    }
                });
                scope.vector_terminals.insert((bus.base_name.clone(), *part), text);
            }
            let mut flows = BTreeMap::new();
            let mut outside = BTreeMap::new();
            if let Some([discipline, access]) = &own {
                let net = ident(&format!("{prefix}{}", bus.base_name));
                self.claim(&target, prefix, &bus.base_name, "bus");
                self.port_nets.push(format!("{discipline} [{}:{}] {net};", bus.msb, bus.lsb));
                // the name of the bus by itself, where the nature of the bus is read
                if natures.contains(&bus.base_name) {
                    scope.subst.insert(bus.base_name.to_string(), net.clone());
                }
                if ground.is_some() {
                    self.port_nets.push(format!("ground [{}:{}] {net};", bus.msb, bus.lsb));
                }
                for bit in lo..=hi {
                    let read = is_read(bit);
                    match bound_bits.get(&bit) {
                        Some(bound) if read => {
                            let port = &bus.base_name;
                            let tie = self.flow_branch(target_id, &target, prefix, port, Some(bit));
                            self.port_nets.push(format!("branch ({bound}, {net}[{bit}]) {tie};"));
                            self.port_nets.push(format!("analog {access}({tie}) <+ 0;"));
                            flows.insert(bit, Some(tie));
                            outside.insert(bit, bound.clone());
                        }
                        Some(bound) => self
                            .port_nets
                            .push(format!("analog {access}({net}[{bit}], {bound}) <+ 0;")),
                        // left open: no flow enters at the bit
                        None if read => {
                            flows.insert(bit, None);
                        }
                        None => (),
                    }
                    bits.insert(bit, format!("{net}[{bit}]"));
                }
            }
            for bit in (lo..=hi).filter(|_| own.is_none()) {
                let text = bound_bits.get(&bit).cloned().unwrap_or_else(|| {
                    let bit_name = bus_bit_name(&bus.base_name, bit);
                    let fresh = self.open_net(target_id, &target, prefix, &bit_name);
                    let discipline = target
                        .nodes
                        .iter()
                        .find(|n| n.name == bit_name)
                        .and_then(|n| n.discipline(self.tree))
                        .map(|d| d.to_string())
                        .unwrap_or_else(|| "electrical".to_owned());
                    extra_decls.push(format!("{discipline} {fresh};"));
                    self.open_nets.insert(fresh.clone());
                    fresh
                });
                bits.insert(bit, text);
            }
            let by_index = ByIndex::new(&bits);
            let open = bits.values().any(|net| self.open_nets.contains(net));
            let port = BusPort { bits, by_index, open, flows, outside };
            scope.bus_ports.insert(bus.base_name.clone(), port);
        }

        // A bit of a bus port that an index selects which is no integer literal is a
        // bit of what the port is connected to. An open port is connected to nothing:
        // it has a new net for every bit, and none that the index could select. Neither
        // has a port that is connected to a concatenation of nets which are not the bits
        // of one bus in their order.
        let has_no_map =
            |port: &Name| scope.bus_ports.get(port).map_or(false, |port| port.by_index.is_none());
        if scope.bus_ports.keys().any(has_no_map) {
            let module_ast = self.module_ast(target.ast_id);
            let base = usize::from(module_ast.syntax().text_range().start());
            let text = module_ast.syntax().text().to_string();
            // an array of a block with the name of the port is none of its bits
            let own = scope.inner_holes(&text, base);
            let is_own = |at: usize| own.iter().any(|(hole, _)| hole.start == at);
            let mut reported = HashSet::new();
            // Behind the name of the module a select is one of the instance of that name,
            // where the module has one: see `Scope::own`, whose names are filled in later
            let is_instance = |item: &ModuleItem| match *item {
                ModuleItem::Instantiation(id) => self.tree[id].name == target.name,
                _ => false,
            };
            let module = if target.items.iter().any(is_instance) { "" } else { &*target.name };
            for select in bus_port_selects(&text, module, has_no_map) {
                let of_port = select.literal.is_none() && !is_own(select.range.start);
                if of_port && reported.insert(select.port.clone()) {
                    let connected = if scope.bus_ports[&select.port].open {
                        "left open, here or further up,"
                    } else {
                        "connected to nets that are not the bits of one bus in their order, \
                         here or further up,"
                    };
                    let error = format!(
                        "bus port '{}' of instance '{}' (module '{}') is {connected} and '{}' \
                         selects a bit of it with an index that is not an integer literal: \
                         connect the port to a bus or to a net",
                        select.port,
                        prefix.strip_suffix("__").unwrap_or(prefix),
                        target.name,
                        &text[select.range.clone()],
                    );
                    self.errors.push((None, error));
                }
            }
        }

        // A branch that the module declares for a port whose flow is read is the branch
        // into that port, also for a path into the instance (`x1.pb`)
        for (branch, (port, _)) in &scope.port_branches {
            if let Some(Some(tie)) = scope.port_flows.get(port) {
                scope.subst.insert(branch.clone(), tie.clone());
            }
        }

        // Bus *ports* are entirely handled above (per-bit) -- the bare
        // base name of a bus port never legally appears standalone in
        // Verilog-A (every use requires a bit-select), so it must not get
        // its own `scope.subst` entry. (As a terminal of a vector branch it
        // does stand alone, and is written by `scope.vector_terminals`.)
        // A named block of the module is an item of the instance as its variables are:
        // "each module instance and named begin-end block define a new branch of the
        // hierarchy" (Verilog-AMS 2023, 6.7). Two instances of the module are two blocks.
        for (name, kind) in declared {
            let is_net = matches!(kind, "net" | "bus");
            let is_port = port_names.iter().any(|port| **port == *name);
            if is_port || (is_net && scope.subst.contains_key(&name)) {
                continue;
            }
            // no item of its own: see above
            if scope.port_branches.contains_key(&name) {
                continue;
            }
            scope.subst.entry(name.clone()).or_insert_with(|| ident(&format!("{prefix}{name}")));
            self.claim(&target, prefix, &name, kind);
        }
        // An element of an array of the instance has a name as well where the instances are
        // flattened (`x1__arr[0]`), which an item of the module can be written with.
        for (name, kind) in element_names(self.tree, &target) {
            self.claim(&target, prefix, &name, kind);
        }

        // the nets that the module uses without a declaration are nets of the instance
        let implicit: Vec<String> = self
            .implicit
            .get(&target_id)
            .into_iter()
            .flat_map(|nets| nets.keys().cloned())
            .collect();
        for name in implicit {
            scope.subst.insert(name.clone(), ident(&format!("{prefix}{name}")));
            self.claim(&target, prefix, &name, "net");
        }

        self.path_names(target_id, &mut scope);
        scope.path = self.path.clone();
        scope.top = self.top.map_or(String::new(), |top| ident(&self.tree[top].name));
        self.name_inner_scopes(&target, prefix, port_binding, Vec::new(), &mut scope);
        self.scopes.insert(self.path.clone(), scope.clone());

        let body = self.render_items(target_id, &scope, param_binding, &port_names, prefix);
        let mut out = extra_decls.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&body);
        out.push_str(&self.implicit_declarations(target_id, prefix));
        self.inner.pop();
        // where the text of the instance begins and where it ends (see `level_mark`)
        let mark = self.level_mark;
        let out = format!("{mark}<{}{mark}{out}{mark}>{mark}", self.levels.len());
        self.levels.push(self.path.join("."));
        out
    }

    /// Marks the names of the analog function and of the named blocks of `item` that are
    /// written with another name than their own (see [`ElabCtx::level_mark`]), in `holes`,
    /// what is written for pieces of the text `text` of the item. Such a name is one of an
    /// inner scope that gets a new name, which `holes` has already, or a name of the
    /// module of an instance, which is written with the names of the instances in front
    /// of it (`scope.subst`): that one is written through a hole here, as the same text.
    fn mark_level_names(
        &mut self,
        item: &ast::ModuleItem,
        text: &str,
        scope: &Scope,
        holes: &mut Vec<(Range<usize>, String)>,
    ) {
        let base = item.syntax().text_range().start();
        let declared = |node: syntax::SyntaxNode| match ast::Function::cast(node.clone()) {
            Some(function) => function.name(),
            None => ast::BlockScope::cast(node)?.name(),
        };
        let names: Vec<ast::Name> = item.syntax().descendants().filter_map(declared).collect();
        for name in names {
            let place = rel_range(base, name.syntax().text_range());
            let source = name.as_name();
            // the name alone, as the tokens of the text have it
            let token = text.get(place.clone()).filter(|raw| !raw.contains(char::is_whitespace));
            if token.map(Name::resolve).as_ref() != Some(&source) {
                continue;
            }
            let hole = match holes.iter().position(|(hole, _)| *hole == place) {
                Some(hole) => hole,
                None => {
                    let Some(flat) = scope.subst.get(&*source) else { continue };
                    holes.push((place, flat.clone()));
                    holes.len() - 1
                }
            };
            let mark = self.level_mark;
            holes[hole].1 = format!("{mark}={}{mark}{}", self.levels.len(), holes[hole].1);
            self.levels.push(source.to_string());
        }
    }

    /// Top-level entry for one module declared directly in the source
    /// file: keeps its header/`endmodule` footer byte-for-byte, only
    /// replacing the item-list region when the module directly contains at
    /// least one instantiation (a module with none is returned verbatim,
    /// unchanged, to keep this pass a no-op for the common case).
    fn flatten_top_level_module(
        &mut self,
        module_id: ItemTreeId<TreeModule>,
        module_ast: &ast::ModuleDecl,
    ) -> String {
        let module = &self.tree[module_id];
        let has_instantiation =
            module.items.iter().any(|it| matches!(it, ModuleItem::Instantiation(_)));
        if !has_instantiation {
            return module_ast.syntax().text().to_string();
        }
        self.check_port_flow_paths(module_ast);

        self.names.clear();
        self.path.clear();
        self.scopes.clear();
        self.path_elements.clear();
        let implicit = self.implicit.get(&module_id).into_iter().flat_map(|nets| nets.keys());
        let implicit: Vec<_> = implicit.map(|name| (name.clone(), "net")).collect();
        // with the elements of its arrays: an item of an instance can get the name of one
        let elements = element_names(self.tree, module);
        let names = declared_names(self.tree, module).into_iter().chain(implicit).chain(elements);
        for (name, kind) in names {
            let origin = Origin {
                item: format!("{kind} '{name}'"),
                path: Vec::new(),
                module: module.name.to_string(),
            };
            self.names.entry(name).or_insert(origin);
        }
        // with the names of its named blocks: a path into an instance is written with a
        // name of the module, and inside a block that declares it it was that of the block
        for (name, item) in block_names(self.tree, module) {
            let origin = Origin { item, path: Vec::new(), module: module.name.to_string() };
            self.names.entry(name).or_insert(origin);
        }

        let items: Vec<_> = module_ast.module_items().collect();
        let base = module_ast.syntax().text_range().start();
        let full = module_ast.syntax().text().to_string();
        let rel_start = rel_range(base, items.first().unwrap().syntax().text_range()).start;
        let rel_end = rel_range(base, items.last().unwrap().syntax().text_range()).end;

        let mut scope = Scope { mark: self.mark, ..Scope::default() };
        self.path_names(module_id, &mut scope);
        // a path to a port of an instance is the net at that port, and a block of the
        // module can have a name that is spelled like the net
        scope.inner = self.inner_scopes(module);
        let is_net =
            |other: &Origin| other.item.starts_with("net ") || other.item.starts_with("bus ");
        let nets = self.names.iter().filter(|(_, other)| is_net(other));
        let nets = nets.map(|(name, _)| name.clone()).collect();
        self.name_inner_scopes(module, "", &HashMap::new(), nets, &mut scope);
        let mut body =
            self.render_items(module_id, &scope, &HashMap::new(), &Default::default(), "");
        body.push_str(&self.implicit_declarations(module_id, ""));
        for line in self.port_nets.drain(..) {
            body.push_str(&line);
            body.push('\n');
        }
        let body = self.write_paths(&body);
        format!("{}{}{}", &full[..rel_start], body, &full[rel_end..])
    }

    /// The names that the paths of `module` can start with, for the scope that its text
    /// is written with: its own name, and the names of its instances.
    ///
    /// A named block in a block of the module can have the name of an instance, or that
    /// of the module: inside of the block around it the name is that block, and elsewhere
    /// in the module it is the instance. The text alone does not say which of the two a
    /// path means, so a path that starts with such a name is refused
    /// ([`ElabCtx::write_paths`]). A named block of the module itself has a name of the
    /// module, which no instance has.
    fn path_names(&self, module_id: ItemTreeId<TreeModule>, scope: &mut Scope) {
        let module = &self.tree[module_id];
        scope.module = module.name.to_string();
        scope.instances = module
            .items
            .iter()
            .filter_map(|item| match *item {
                ModuleItem::Instantiation(id) => Some(self.tree[id].name.to_string()),
                _ => None,
            })
            .collect();
        let blocks: HashSet<String> = self
            .module_ast(module.ast_id)
            .syntax()
            .descendants()
            .filter_map(ast::BlockStmt::cast)
            .filter_map(|block| block.block_scope()?.name())
            .map(|name| name.as_name().to_string())
            .collect();
        let names = scope.instances.iter().chain([&scope.module]);
        scope.ambiguous = names.filter(|name| blocks.contains(*name)).cloned().collect();
    }

    /// A value that an instantiation assigns to a parameter is the default value of that
    /// parameter where the instance is flattened, and a parameter refers to parameters
    /// that are written before it: a path in such a value leads into an instance that is
    /// written in front of the instantiation. One that is written behind it is refused
    /// here, with the place of the instantiation, and not as an error of the flattened
    /// text.
    fn check_parameter_paths(
        &mut self,
        inst: &ast::Instantiation,
        param_binding: &HashMap<Name, String>,
    ) {
        let mut params: Vec<_> = param_binding.iter().collect();
        params.sort();
        for (param, value) in params {
            let mut marks = value.split(self.mark).skip(1).step_by(2);
            let behind = marks.find_map(|mark| {
                let (from, names) = mark.split_once(PATH_FROM)?;
                let first = names.split(PATH_NAME).next()?;
                let mut at: Vec<String> = from
                    .split(PATH_NAME)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect();
                at.push(first.to_owned());
                (!self.scopes.contains_key(&at)).then(|| first.to_owned())
            });
            if let Some(instance) = behind {
                let error = format!(
                    "the value of the parameter '{param}' refers into the instance '{instance}', \
                     which is written behind this instantiation: a parameter refers to what is \
                     written before it"
                );
                self.errors.push((Some(inst.syntax().text_range()), error));
            }
        }
    }

    /// `text` with every path into an instance as the name that its item has in the module
    /// that is being flattened (see [`PATH_NAME`]): `x1.mid` is `x1__mid`, `x1.p` the net
    /// that the port `p` of `x1` is connected to, `x1.y.g` is `x1__y__g`, and `x1.blk.k`
    /// is `x1__blk.k`, the parameter `k` of the named block that `blk` of `x1` is there.
    fn write_paths(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find(self.mark) {
            out.push_str(&rest[..start]);
            let marked = &rest[start + self.mark.len_utf8()..];
            let Some(len) = marked.find(self.mark) else {
                rest = &rest[start..];
                break;
            };
            let (from, names) = marked[..len].split_once(PATH_FROM).unwrap_or_default();
            let from = from.split(PATH_NAME).filter(|name| !name.is_empty());
            let from: Vec<String> = from.map(str::to_owned).collect();
            let names: Vec<&str> = names.split(PATH_NAME).collect();
            rest = &marked[len + self.mark.len_utf8()..];
            let found = match self.flat_port_element(&from, &names, rest) {
                Some(Ok(found)) => Some(found),
                Some(Err(message)) => {
                    self.errors.push((None, message));
                    out.push_str(&names.join("."));
                    continue;
                }
                None => self.flat_bus_port_bit(&from, &names, rest),
            };
            match found {
                Some((net, index)) => {
                    out.push_str(&ended(&net));
                    rest = &rest[index..];
                }
                None => out.push_str(&self.flat_path(from, &names)),
            }
        }
        out.push_str(rest);
        out
    }

    /// The instance that the path `names` leads into, as the names that its items have,
    /// and the names of the path that follow those of the instances. The path is written
    /// in the module of the instance `at` (the module that is being flattened if `at` is
    /// empty). `None` if it leads into no instance.
    fn path_scope<'n>(
        &self,
        at: &[String],
        names: &'n [&'n str],
    ) -> Option<(&Scope, &'n [&'n str])> {
        let mut at = at.to_vec();
        // the last name is an item
        let mut rest = names;
        while rest.len() > 1 {
            at.push(rest[0].to_owned());
            if !self.scopes.contains_key(&at) {
                at.pop();
                break;
            }
            rest = &rest[1..];
        }
        let scope = self.scopes.get(&at).filter(|_| rest.len() < names.len())?;
        Some((scope, rest))
    }

    /// `x1.d[1]`, the bit of a bus port of an instance: the net that it is connected to,
    /// and the length of its index in `behind`, the text that follows the path. `None`
    /// if the path leads to no bus port, or if no index follows it.
    ///
    /// An index that is no integer literal (`x1.d[i]` under a genvar, `x1.d[1-1]`) has its
    /// value where the body is lowered: the bit is the bit-select of what the port is
    /// connected to, as in the text of the instance itself (see [`find_bus_port_holes`]),
    /// and `None` where the nets of the bits are not the bits of one bus and not one net
    /// (see [`ByIndex::new`]). The names of the index are names of the module that the path
    /// is written in, and are written as such already: nothing of the instance renames them.
    fn flat_bus_port_bit(
        &self,
        at: &[String],
        names: &[&str],
        behind: &str,
    ) -> Option<(String, usize)> {
        let (scope, rest) = self.path_scope(at, names)?;
        let [port] = rest else { return None };
        let port = scope.bus_ports.get(&Name::resolve(port))?;
        let Some((bit, index)) = literal_index(behind) else {
            // the bit-select that `behind` starts with, read behind a name in its place
            let selects = bus_port_selects(&format!("d{behind}"), "", |_| true);
            let select = selects.first().filter(|select| select.range.start == 0)?;
            let index = &behind[select.index.start - 1..select.index.end - 1];
            // the nets of the bits, as below
            let mut nets = port.bits.clone();
            nets.extend(port.outside.clone());
            let by_index = ByIndex::new(&nets).filter(|_| !index.contains(self.mark))?;
            return Some((by_index.select(index), select.range.end - 1));
        };
        // a bit whose flow the module of the instance reads: the net that it is connected
        // to, as for a port whose flow is read (see `flat_path`)
        let net = port.outside.get(&bit).or_else(|| port.bits.get(&bit))?;
        Some((net.clone(), index))
    }

    /// `x1.pd[1]`, an element of the branch that the module of an instance declares for a
    /// bus port (`branch (<d>) pd;`): the branch whose flow is the flow into the bit of
    /// that element, and the length of its index in `behind`, the text that follows the
    /// path. "Potential and flow access for named and unnamed branches (including port
    /// branches) can be done hierarchically." (Verilog-AMS 2023, 6.7.1) The index is an
    /// integer literal: the bit of the element is known here, where a branch is made for
    /// it (a bit of a bus port by a path has any index, see
    /// [`flat_bus_port_bit`](Self::flat_bus_port_bit)). The bit of the element is behind
    /// a branch for this path if the module of the instance does not read the element
    /// itself (see [`note_path_elements`](Self::note_path_elements)). What cannot be
    /// written is an error, with its message.
    ///
    /// `None` if the path leads to no such branch, and for one of a port that the instance
    /// leaves open: [`flat_path`](Self::flat_path) says of it what it says of the branch
    /// of such a port that is one net.
    fn flat_port_element(
        &self,
        at: &[String],
        names: &[&str],
        behind: &str,
    ) -> Option<Result<(String, usize), String>> {
        let (scope, rest) = self.path_scope(at, names)?;
        let [branch] = rest else { return None };
        let elements = scope.port_elements.get(&Name::resolve(branch))?;
        let (port, _) = scope.port_branches.get(*branch)?;
        if scope.connected.get(port) != Some(&true) {
            return None;
        }
        let written = names.join(".");
        let Some((element, index)) = literal_index(behind) else {
            return Some(Err(format!(
                "path '{written}': '{branch}' is the branch of a bus port of an instance, and a \
                 path leads to one element of it that an integer selects ('{written}[0]')"
            )));
        };
        let flows = &scope.bus_ports.get(&Name::resolve(port))?.flows;
        Some(match elements.get(&element).and_then(|bit| flows.get(bit)) {
            Some(Some(tie)) => Ok((tie.clone(), index)),
            _ => Err(format!(
                "path '{written}[{element}]': '{branch}[{element}]' is an element of the branch \
                 of the port '{port}' of an instance, and no branch leads into that bit of the \
                 port: a path to such an element is not supported"
            )),
        })
    }

    /// The path `names`, written in the module of the instance `at` (the module that is
    /// being flattened if `at` is empty), as it is in the flattened module
    fn flat_path(&mut self, at: Vec<String>, names: &[&str]) -> String {
        let written = names.join(".");
        if let [name] = *names {
            // the first name of a path that can be a named block as well
            let module = match self.scopes.get(&at) {
                Some(scope) => scope.module.clone(),
                None => self.top.map_or(String::new(), |top| self.tree[top].name.to_string()),
            };
            let what = if name == module { "the module itself" } else { "an instance of it" };
            let error = format!(
                "a path of module '{module}' starts with '{name}', which is {what} and a named \
                 block in a block of the module: rename one of the two"
            );
            if !self.errors.iter().any(|(_, said)| *said == error) {
                self.errors.push((None, error));
            }
            return ident(name);
        }
        let found = self.path_scope(&at, names);
        let rest = found.map_or(names, |(_, rest)| rest);
        let scope = found.map(|(scope, _)| scope);
        let text = scope.and_then(|scope| {
            // The port of an instance whose flow the module of the instance reads: the net
            // that it is connected to, and not the net of the instance behind the branch
            // whose flow is the flow into the port. "An access function in a module can
            // have one or more hierarchical net references to nets in other module
            // instances. In these cases, a new unnamed branch is created in the module
            // containing the access function call." (Verilog-AMS 2023, 5.5.4) What such a
            // branch carries does not enter the instance at its port.
            if let [port] = *rest {
                if let Some(net) = scope.port_outside.get(port) {
                    return Some(net.clone());
                }
            }
            // a name of the module of the instance is that item of the instance, and a
            // name behind it is one of a named block: as in the text of the instance
            let first = scope.subst.get(rest[0])?;
            let own = |name: &str| scope.subst.get(name).cloned().unwrap_or_else(|| ident(name));
            let behind =
                rest[1..].iter().map(|name| scope.inner_name(name).unwrap_or_else(|| own(name)));
            let names: Vec<String> = [first.clone()].into_iter().chain(behind).collect();
            Some(names.iter().map(|name| ended(name)).collect::<Vec<_>>().join("."))
        });
        match text {
            Some(text) => ended(&text),
            None => {
                let is_bus_port = scope
                    .map_or(false, |scope| scope.bus_ports.contains_key(&Name::resolve(rest[0])));
                let open_port = scope.and_then(|scope| scope.port_branches.get(rest[0]));
                let message = if is_bus_port {
                    format!(
                        "path '{written}': '{}' is a bus port of an instance, and a path leads \
                         to one bit of it that an integer selects ('{written}[0]')",
                        rest[0],
                    )
                } else if let Some((port, _)) = open_port {
                    // such a branch of a port that is connected is in `subst`, and an
                    // element of one of a bus port is written by `flat_port_element`
                    format!(
                        "path '{written}': '{}' is a branch of the port '{port}' of an \
                         instance, and that port is left open: no flow enters there, and a \
                         path to such a branch is not supported",
                        rest[0],
                    )
                } else {
                    format!("path '{written}' leads to no item of an instance")
                };
                self.errors.push((None, message));
                written
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(actual: &str, formal: &str) -> String {
        format!(
            r#"
`include "disciplines.vams"
module pair(p);
    inout [{formal}] p;
    electrical [{formal}] p;
    analog begin
        I(p[0]) <+ V(p[0]);
        I(p[1]) <+ 2 * V(p[1]);
    end
endmodule
module top(a);
    inout [0:3] a;
    electrical [0:3] a;
    pair child({actual});
endmodule
"#
        )
    }

    /// What marks the paths of a file that has no such character (see [`ElabCtx::mark`])
    const MARK: char = '\u{1}';

    fn flattened(source: &str) -> String {
        let db = CompilationDB::new_virtual(source).unwrap();
        assert_eq!(db.compilation_unit().test_diagnostics(&db), "");
        db.parse(db.compilation_unit().root_file()).tree().syntax().text().to_string()
    }

    #[test]
    fn unresolved_child_module_keeps_its_diagnostic() {
        let source = r#"
`include "disciplines.vams"
module top(a);
    inout [0:3] a;
    electrical [0:3] a;
    missing child(a[0:1]);
endmodule
"#;
        let db = CompilationDB::new_virtual(source).unwrap();
        let diagnostics = db.compilation_unit().test_diagnostics(&db);
        assert!(diagnostics.contains("unknown module 'missing'"), "{diagnostics}");
        let text = db.parse(db.compilation_unit().root_file()).tree().syntax().text().to_string();
        assert!(text.contains("missing child(a[0:1]);"), "{text}");
    }

    #[test]
    fn positional_and_named_slices_preserve_bit_identity() {
        for actual in ["a[2:3]", ".p(a[2:3])", "a[1+1:3]"] {
            let out = flattened(&source(actual, "0:1"));
            assert!(out.contains("I(a[2]) <+ V(a[2])"), "{out}");
            assert!(out.contains("I(a[3]) <+ 2 * V(a[3])"), "{out}");
        }
    }

    #[test]
    fn opposite_range_directions_map_in_declaration_order() {
        let out = flattened(&source("a[3:2]", "0:1"));
        assert!(out.contains("I(a[3]) <+ V(a[3])"), "{out}");
        assert!(out.contains("I(a[2]) <+ 2 * V(a[2])"), "{out}");
        let out = flattened(&source("a[2:3]", "1:0"));
        assert!(out.contains("I(a[3]) <+ V(a[3])"), "{out}");
        assert!(out.contains("I(a[2]) <+ 2 * V(a[2])"), "{out}");
    }

    #[test]
    fn nested_slices_resolve_through_parent_bus_bindings() {
        let source = source("a[2:3]", "0:1").replace("pair child(a[2:3]);", "wrapper child(a);")
            + r#"
module wrapper(b);
    inout [0:3] b;
    electrical [0:3] b;
    pair inner(.p(b[2:3]));
endmodule
"#;
        let out = flattened(&source);
        assert!(out.contains("I(a[2]) <+ V(a[2])"), "{out}");
        assert!(out.contains("I(a[3]) <+ 2 * V(a[3])"), "{out}");
    }

    #[test]
    fn single_bit_slice_connects_to_scalar_port() {
        let source = r#"
`include "disciplines.vams"
module scalar(p);
    inout p;
    electrical p;
    analog I(p) <+ V(p);
endmodule
module top(a);
    inout [0:3] a;
    electrical [0:3] a;
    scalar child(a[2:2]);
endmodule
"#;
        let out = flattened(source);
        assert!(out.contains("I(a[2]) <+ V(a[2])"), "{out}");
        assert!(CompilationDB::new_virtual(&source.replace("a[2:2]", "a[2:3]")).is_err());
    }

    #[test]
    fn whole_buses_follow_declaration_order() {
        let out = flattened(&source("a", "0:1").replace("[0:3] a", "[3:2] a"));
        assert!(out.contains("I(a[3]) <+ V(a[3])"), "{out}");
        assert!(out.contains("I(a[2]) <+ 2 * V(a[2])"), "{out}");
    }

    #[test]
    fn slices_support_arbitrary_widths_and_nonzero_formal_indices() {
        for width in [1, 3, 7, 17, 64] {
            for descending in [false, true] {
                let last = 100 + width - 1;
                let actual = if descending { format!("{last}:100") } else { format!("100:{last}") };
                let contributions: String = (0..width)
                    .map(|i| format!("I(p[{}]) <+ {} * V(p[{}]);\n", 8 + i, i + 1, 8 + i))
                    .collect();
                let source = format!(
                    r#"
`include "disciplines.vams"
module child(p);
    inout [8:{}] p;
    electrical [8:{}] p;
    analog begin
        {contributions}
    end
endmodule
module top(a);
    inout [100:200] a;
    electrical [100:200] a;
    child c(.p(a[{actual}]));
endmodule
"#,
                    8 + width - 1,
                    8 + width - 1
                );
                let out = flattened(&source);
                for i in 0..width {
                    let actual_bit = if descending { last - i } else { 100 + i };
                    let expected = format!("I(a[{actual_bit}]) <+ {} * V(a[{actual_bit}])", i + 1);
                    assert!(
                        out.contains(&expected),
                        "width={width}, descending={descending}: {out}"
                    );
                }
            }
        }
    }

    #[test]
    fn invalid_slices_report_errors_instead_of_broadcasting() {
        for (actual, message) in [
            ("a[0:2]", "width mismatch connecting 'a[0:2]' (3 nets) to bus port 'p' (2 bits)"),
            ("a[3:4]", "outside the declared range"),
            ("a[0:x]", "constant integer bounds"),
            ("a[0:1/0]", "constant integer bounds"),
            ("missing[0:1]", "does not name a bus"),
            ("a", "width mismatch connecting 'a' (4 nets) to bus port 'p' (2 bits)"),
        ] {
            let error = match CompilationDB::new_virtual(&source(actual, "0:1")) {
                Ok(_) => panic!("accepted invalid slice {actual}"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{error}");
        }
    }

    /// A module with a bus port of four bits, each with a conductance of its own to the
    /// scalar port, and a parent with the instance `child` of it that is connected as
    /// `conn` says
    fn quad(conn: &str, formal: &str, direction: &str) -> String {
        format!(
            r#"
`include "disciplines.vams"
module quad(p, s);
    {direction} [{formal}] p;
    inout s;
    electrical [{formal}] p;
    electrical s;
    analog begin
        I(p[0], s) <+ 1 * V(p[0], s);
        I(p[1], s) <+ 2 * V(p[1], s);
        I(p[2], s) <+ 3 * V(p[2], s);
        I(p[3], s) <+ 4 * V(p[3], s);
    end
endmodule
module top(a, b, c, d, g);
    inout [0:3] a;
    inout [5:4] b;
    inout c, d, g;
    electrical [0:3] a;
    electrical [5:4] b;
    electrical c, d, g;
    quad child({conn});
endmodule
"#
        )
    }

    /// The nets that the bits 0 to 3 of the port `p` of `quad` are connected to in the
    /// flattened text, and the net of its scalar port
    fn quad_nets(out: &str) -> String {
        let top = &out[out.find("module top").unwrap()..];
        let mut nets = Vec::new();
        for factor in 1..=4 {
            let at = top.find(&format!(") <+ {factor} * V(")).unwrap_or_else(|| panic!("{top}"));
            let branch = &top[top[..at].rfind("I(").unwrap() + 2..at];
            let (bit, scalar) = branch.rsplit_once(", ").unwrap();
            if factor == 1 {
                nets.push(scalar.to_owned());
            }
            nets.insert(nets.len() - 1, bit.to_owned());
        }
        nets.join(" ")
    }

    // "a vector net formed as a result of the concatenation operator" is one of the four
    // port expressions (Verilog-AMS 2023, 6.5.5), and "a vector port can be connected to a
    // vector net or concatenated net expression of the matching width" (6.5.7.1). The
    // leftmost net of the concatenation is the leftmost bit of the port.
    #[test]
    fn concatenation_connects_a_bus_port() {
        for (conn, formal, nets) in [
            ("{c, d, a[0], a[1]}, g", "3:0", "a[1] a[0] d c g"),
            ("{c, d, a[0], a[1]}, g", "0:3", "c d a[0] a[1] g"),
            (".s(g), .p({c, d, a[0], a[1]})", "3:0", "a[1] a[0] d c g"),
            (".p({ c ,d,a [0], a[ 1 ] }), .s(g)", "0:3", "c d a[0] a[1] g"),
            // a part-select in the order that it is written, a bus in that of its range
            ("{a[1:2], b}, g", "3:0", "b[4] b[5] a[2] a[1] g"),
            ("{a[2:1], b[4:5]}, g", "0:3", "a[2] a[1] b[4] b[5] g"),
            ("{a}, g", "3:0", "a[3] a[2] a[1] a[0] g"),
            ("{a}, g", "0:3", "a[0] a[1] a[2] a[3] g"),
            ("{b, b}, g", "0:3", "b[5] b[4] b[5] b[4] g"),
            // an index that is a constant expression
            ("{a[1+1], a[2-2], a[(3)], a[4/4]}, g", "0:3", "a[2] a[0] a[3] a[1] g"),
            // concatenations in a concatenation
            ("{c, {d, {a[0]}}, a[3]}, g", "0:3", "c d a[0] a[3] g"),
            ("{{c, d}, {a[0:1]}}, g", "3:0", "a[1] a[0] d c g"),
            ("{{{{c}}}, b, d}, g", "0:3", "c b[5] b[4] d g"),
            // a concatenation of one net is that net
            ("a, {g}", "0:3", "a[0] a[1] a[2] a[3] g"),
            ("a, {b[4:4]}", "0:3", "a[0] a[1] a[2] a[3] b[4]"),
            ("{a[3:0]}, {{a[2]}}", "0:3", "a[3] a[2] a[1] a[0] a[2]"),
        ] {
            let out = flattened(&quad(conn, formal, "inout"));
            assert_eq!(quad_nets(&out), nets, "{conn} to [{formal}]");
        }
    }

    // "A replication operation may have a replication constant with a value of zero. ... A
    // replication with a zero replication constant is considered to have a size of zero and
    // is ignored." "Unlike regular concatenations, expressions containing replications ...
    // shall not be connected to output or inout ports." (Verilog-AMS 2023, 4.2.13)
    #[test]
    fn replication_connects_an_input_port() {
        for (conn, formal, nets) in [
            ("{4{c}}, g", "0:3", "c c c c g"),
            ("{{2{c}}, a[0:1]}, g", "0:3", "c c a[0] a[1] g"),
            ("{d, {3{c}}}, g", "3:0", "c c c d g"),
            ("{{2{c, d}}}, g", "0:3", "c d c d g"),
            ("{2{b}}, g", "0:3", "b[5] b[4] b[5] b[4] g"),
            ("{{1+1{c}}, {4/2{d}}}, g", "0:3", "c c d d g"),
            ("{{2{{2{c}}}}}, g", "0:3", "c c c c g"),
            ("{{0{c}}, a}, g", "0:3", "a[0] a[1] a[2] a[3] g"),
            ("{a, {2-2{c, d}}}, g", "0:3", "a[0] a[1] a[2] a[3] g"),
        ] {
            let out = flattened(&quad(conn, formal, "input"));
            assert_eq!(quad_nets(&out), nets, "{conn} to [{formal}]");
        }
    }

    #[test]
    fn invalid_concatenations_are_refused() {
        for (conn, direction, message) in [
            // "the sizes of the ports and net need to match" (6.5.7.1)
            (
                "{c, d}, g",
                "inout",
                "width mismatch connecting '{c, d}' (2 nets) to bus port 'p' (4 bits)",
            ),
            (
                "{a, c}, g",
                "inout",
                "width mismatch connecting '{a, c}' (5 nets) to bus port 'p' (4 bits)",
            ),
            ("{a[0:2]}, g", "inout", "(3 nets) to bus port 'p' (4 bits)"),
            ("{4{a}}, g", "input", "(16 nets) to bus port 'p' (4 bits)"),
            ("a, {c, d}", "inout", "'{c, d}' has 2 nets and cannot connect to scalar port 's'"),
            ("a, {b}", "inout", "'{b}' has 2 nets and cannot connect to scalar port 's'"),
            // what is no net
            ("{c, d, 1, 0}, g", "inout", "'1' in the concatenation '{c, d, 1, 0}' is not a net"),
            ("{c, d, c + d, a[0]}, g", "inout", "'c + d' in the concatenation"),
            ("{c, d, (c), a[0]}, g", "inout", "'(c)' in the concatenation"),
            ("{c, d, V(c), a[0]}, g", "inout", "'V(c)' in the concatenation"),
            ("{c, d, \"c\", a[0]}, g", "inout", "in the concatenation"),
            // "It should not be confused with the assignment pattern '{ }" (4.2.13)
            ("'{c, d, a[0], a[1]}, g", "inout", "is an assignment pattern, not a concatenation"),
            ("{c, d, '{a[0], a[1]}}, g", "inout", "is an assignment pattern, not a concatenation"),
            // bits that the bus does not have
            ("{a[3:4], c, d}, g", "inout", "outside the declared range"),
            ("{a[4], c, d, g}, g", "inout", "'a[4]' is outside the declared range of 'a'"),
            ("{a[-1], c, d, g}, g", "inout", "outside the declared range"),
            ("{a[0:x], c, d}, g", "inout", "constant integer bounds"),
            ("{missing[0:1], c, d}, g", "inout", "does not name a bus"),
            ("{c[0], c, d, g}, g", "inout", "'c[0]' does not name a bit of a bus"),
            // replications
            (
                "{4{c}}, g",
                "inout",
                "'{4{c}}' has a replication and cannot be connected to the inout port 'p'",
            ),
            (
                "{{2{c}}, a[0:1]}, g",
                "output",
                "has a replication and cannot be connected to the output port 'p'",
            ),
            (
                "a, {1{g}}",
                "inout",
                "has a replication and cannot be connected to the inout port 's'",
            ),
            (
                "{{0-1{c}}, a}, g",
                "input",
                "the replication constant of '{0-1{c}}' is not a constant integer of zero or more",
            ),
            // a parameter is a constant, and has its value when the simulation is set up
            (
                "{{x{c}}, a}, g",
                "input",
                "the replication constant of '{x{c}}' is not made of integer literals and \
                 integer operators: the nets that a port is connected to are known when the \
                 module is compiled",
            ),
            ("{{2*x{c}}, a}, g", "input", "is not made of integer literals and integer operators"),
            ("{{1.5{c}}, a}, g", "input", "the replication constant of '{1.5{c}}'"),
            // "Such a replication shall appear only within a concatenation in which at
            // least one of the operands of the concatenation has a positive size."
            ("{0{c}}, g", "input", "'{0{c}}' has no net"),
            ("{{0{c}}, {0{d}}}, g", "input", "has no net"),
        ] {
            let error = match CompilationDB::new_virtual(&quad(conn, "0:3", direction)) {
                Ok(_) => panic!("accepted {conn}"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{conn}: {error}");
        }
    }

    // The nets of a concatenation are named in the module that has the instance: where
    // that module is an instance itself, they are what its ports are connected to.
    #[test]
    fn concatenations_resolve_through_parent_bindings() {
        let source = quad("{c, d, a[0], a[1]}, g", "0:3", "inout")
            .replace("quad child({c, d, a[0], a[1]}, g);", "wrapper child({c, d, a[0:1]}, {g});")
            + r#"
module wrapper(w, t);
    inout [3:0] w;
    inout t;
    electrical [3:0] w;
    electrical t, n;
    quad inner({w[0], n, w[3:2]}, t);
    quad second(.s(n), .p({w[2:1], t, w[0]}));
endmodule
"#;
        let out = flattened(&source);
        let top = &out[out.find("module top").unwrap()..];
        // w[3] is c, w[2] is d, w[1] is a[0], w[0] is a[1]; n is a net of the instance
        for line in [
            "I(a[1], g) <+ 1 * V(a[1], g);",
            "I(child__n, g) <+ 2 * V(child__n, g);",
            "I(c, g) <+ 3 * V(c, g);",
            "I(d, g) <+ 4 * V(d, g);",
            "I(d, child__n) <+ 1 * V(d, child__n);",
            "I(a[0], child__n) <+ 2 * V(a[0], child__n);",
            "I(g, child__n) <+ 3 * V(g, child__n);",
            "I(a[1], child__n) <+ 4 * V(a[1], child__n);",
        ] {
            assert!(top.contains(line), "{line}: {top}");
        }
    }

    // A bit of a bus port that an index selects which is no integer literal is a bit of
    // what the port is connected to: that is one bus in its order or against it, or one
    // net. A concatenation of the bits of one bus in their order is that bus; any other is
    // refused where such an index is used.
    #[test]
    fn computed_index_of_a_concatenated_bus_port() {
        let looped = |conn: &str, direction: &str| {
            quad(conn, "0:3", direction).replace(
                "I(p[3], s) <+ 4 * V(p[3], s);",
                "I(p[3], s) <+ 4 * V(p[3], s);\n        for (i = 0; i < 4; i = i + 1) I(p[i], s) <+ 5 * V(p[i], s);",
            )
            .replace("electrical s;", "electrical s;\n    genvar i;")
        };
        let out = flattened(&looped("{a[0], a[1], a[2:3]}, g", "inout"));
        assert!(out.contains("I(a[child__i], g) <+ 5 * V(a[child__i], g);"), "{out}");
        let out = flattened(&looped("{a[3:2], a[1], a[0]}, g", "inout"));
        assert!(out.contains("I(a[3 - (child__i)], g) <+ 5 * V(a[3 - (child__i)], g);"), "{out}");
        let out = flattened(&looped("{4{c}}, g", "input"));
        assert!(out.contains("I(c, g) <+ 5 * V(c, g);"), "{out}");

        let error = match CompilationDB::new_virtual(&looped("{c, d, a[0], a[1]}, g", "inout")) {
            Ok(_) => panic!("accepted a computed index of a concatenation"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.contains(
                "bus port 'p' of instance 'child' (module 'quad') is connected to nets that \
                 are not the bits of one bus in their order, here or further up, and 'p[i]' \
                 selects a bit of it with an index that is not an integer literal"
            ),
            "{error}"
        );
    }

    // What a port is connected to is a net of the module that has the instance: "a simple
    // net identifier", "a scalar member of a vector net or port declared within the
    // module", "a sub-range of a vector net", a concatenation (Verilog-AMS 2023, 6.5.5).
    // Before, a name that is no net was put into the text of the instance, and the errors
    // came from that text: one for each place where the instance uses the port, in a file
    // that nobody wrote.
    #[test]
    fn what_is_no_net_is_refused_at_the_connection() {
        let source = |conn: &str| {
            quad(conn, "0:3", "inout").replace(
                "    electrical c, d, g;\n",
                "    electrical c, d, g;\n    parameter integer K = 1;\n    real x;\n    real \
                 y[0:3];\n    genvar i;\n    event ev;\n    branch (c, d) br;\n    analog \
                 function real f;\n        input u;\n        real u;\n        f = \
                 u;\n    endfunction\n    analog begin : blk\n        x = 1;\n    end\n",
            )
        };
        for (conn, message) in [
            ("a, K", "'K' is a parameter of module 'top', not a net"),
            ("a, x", "'x' is a variable of module 'top', not a net"),
            ("a, y", "'y' is an array variable of module 'top', not a net"),
            ("a, br", "'br' is a branch of module 'top', not a net"),
            ("a, f", "'f' is a function of module 'top', not a net"),
            ("a, i", "'i' is a genvar of module 'top', not a net"),
            ("a, ev", "'ev' is a named event of module 'top', not a net"),
            ("a, child", "'child' is an instance of module 'top', not a net"),
            ("a, blk", "'blk' is a block of module 'top', not a net"),
            ("a, 1", "'1' is not a net"),
            ("a, c + d", "'c + d' is not a net"),
            ("a, V(c)", "'V(c)' is not a net"),
            ("a, (c)", "'(c)' is not a net"),
            ("a, \"c\"", "is not a net"),
            (
                "a, a[K]",
                "the index of 'a[K]' is not made of integer literals and integer operators",
            ),
            ("a, a[x + 1]", "the index of 'a[x + 1]' is not made of integer literals"),
            ("a, a[4]", "'a[4]' is outside the declared range of 'a'"),
            ("a, c[0]", "'c[0]' does not name a bit of a bus"),
            ("a, K[0]", "'K[0]' does not name a bit of a bus"),
            ("{c, d, K, g}, g", "'K' is a parameter of module 'top', not a net"),
            ("a, top.c", "'top.c' is not a net of module 'top'"),
            ("a, nosuch[0]", "'nosuch[0]' does not name a bit of a bus"),
            ("a, nosuch[0:0]", "bus slice 'nosuch[0:0]' does not name a bus"),
            ("{a[0], a[K], c, d}, g", "the index of 'a[K]' is not made of integer literals"),
            ("{4{x}}, g", "'x' is a variable of module 'top', not a net"),
        ] {
            let error = match CompilationDB::new_virtual(&source(conn)) {
                Ok(_) => panic!("accepted {conn}"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{conn}: {error}");
            // once, at the connection
            assert_eq!(error.matches("-->").count(), 1, "{conn}: {error}");
            assert!(error.contains("quad child("), "{conn}: {error}");
        }

        // the name of an array of instances
        let array = blocks("leaf x[0:1](a, b);\n    leaf y(a, x);", "");
        let error = match CompilationDB::new_virtual(&array) {
            Ok(_) => panic!("accepted the name of an array of instances"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("'x' is an instance of module 'top', not a net"), "{error}");
        assert_eq!(error.matches("-->").count(), 1, "{error}");

        // once, however many instances the module with the connection has: it is flattened
        // for each of them, and by itself
        for instances in ["", "mid x1(c, d);", "mid x1(c, d), x2(c, d), x3(d, g);"] {
            let source = format!(
                r#"
`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ V(p, n);
endmodule
module mid(p, n);
    inout p, n;
    electrical p, n, x;
    parameter real xx = 1;
    leaf u1(p, x), u2(xx, n);
endmodule
module top(c, d, g);
    inout c, d, g;
    electrical c, d, g;
    {instances}
    analog I(c, d) <+ V(c, d);
endmodule
"#
            );
            let error = match CompilationDB::new_virtual(&source) {
                Ok(_) => panic!("accepted {instances}"),
                Err(error) => error.to_string(),
            };
            assert_eq!(
                error.matches("'xx' is a parameter of module 'mid', not a net").count(),
                1,
                "{instances}: {error}"
            );
            assert_eq!(error.matches("-->").count(), 1, "{instances}: {error}");
            assert!(error.contains("leaf u1(p, x), u2(xx, n);"), "{instances}: {error}");
        }

        // a bit with an index that is known here is that bit
        for (conn, nets) in [
            ("a, a[1+1]", "a[0] a[1] a[2] a[3] a[2]"),
            ("a, a[3-3]", "a[0] a[1] a[2] a[3] a[0]"),
            ("a, a[(1)]", "a[0] a[1] a[2] a[3] a[1]"),
            ("a, b[5]", "a[0] a[1] a[2] a[3] b[5]"),
        ] {
            let out = flattened(&source(conn));
            assert_eq!(quad_nets(&out), nets, "{conn}");
        }
    }

    // "A scalar port can be connected to a scalar net and a vector port can be connected to
    // a vector net or concatenated net expression of the matching width. In other words,
    // the sizes of the ports and net need to match." (Verilog-AMS 2023, 6.5.7.1). Before, a
    // net at a bus port was tied to every bit of it without a word, and a bus at a scalar
    // port was written into the text of the instance, whose errors named that text.
    #[test]
    fn the_sizes_of_a_port_and_of_its_connection_match() {
        for (conn, message) in [
            ("c, g", "width mismatch connecting 'c' (1 net) to bus port 'p' (4 bits)"),
            ("b, g", "width mismatch connecting 'b' (2 nets) to bus port 'p' (4 bits)"),
            ("a[1:1], g", "width mismatch connecting 'a[1:1]' (1 net) to bus port 'p' (4 bits)"),
            ("a, b", "the bus 'b' has 2 bits and cannot connect to scalar port 's'"),
            ("a, a", "the bus 'a' has 4 bits and cannot connect to scalar port 's'"),
            (".s(b), .p(a)", "the bus 'b' has 2 bits and cannot connect to scalar port 's'"),
        ] {
            let error = match CompilationDB::new_virtual(&quad(conn, "0:3", "inout")) {
                Ok(_) => panic!("accepted {conn}"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{conn}: {error}");
            // once, at the connection
            assert_eq!(error.matches("-->").count(), 1, "{conn}: {error}");
            assert!(error.contains("quad child("), "{conn}: {error}");
        }

        // a bus of one bit is of the size of a net, at a scalar port and at a bus port
        let one = r#"
`include "disciplines.vams"
module one(p, s);
    inout [2:2] p;
    inout s;
    electrical [2:2] p;
    electrical s;
    analog I(p[2], s) <+ V(p[2], s);
endmodule
module top(c, d, v);
    inout c, d;
    inout [7:7] v;
    electrical c, d;
    electrical [7:7] v;
    one x1(c, v), x2(v, c), x3(v[7:7], d);
endmodule
"#;
        let out = flattened(one);
        let top = &out[out.find("module top").unwrap()..];
        for branch in
            ["I(c, v[7]) <+ V(c, v[7]);", "I(v[7], c) <+ V(v[7], c);", "I(v[7], d) <+ V(v[7], d);"]
        {
            assert!(top.contains(branch), "{branch}: {top}");
        }

        // An array of instances: a bus at a scalar port has one bit for each instance, the
        // lowest bit for the instance with the lowest index.
        let rows = |inst: &str| {
            format!(
                r#"
`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1;
    analog I(p, n) <+ g * V(p, n);
endmodule
module top(a, b, c, v);
    inout [0:2] a;
    inout [1:0] b;
    inout c;
    inout [7:7] v;
    electrical [0:2] a;
    electrical [1:0] b;
    electrical c;
    electrical [7:7] v;
    {inst}
endmodule
"#
            )
        };
        for (inst, branches) in [
            (
                "leaf x[0:2](a, c);",
                &[
                    "I(a[0], c) <+ x_0__g * V(a[0], c);",
                    "I(a[1], c) <+ x_1__g * V(a[1], c);",
                    "I(a[2], c) <+ x_2__g * V(a[2], c);",
                ][..],
            ),
            (
                "leaf x[3:1](c, a);",
                &["I(c, a[0]) <+ x_1__g *", "I(c, a[1]) <+ x_2__g *", "I(c, a[2]) <+ x_3__g *"],
            ),
            // an array of one instance, and a net at the port of every instance
            ("leaf x[5:5](v, c);", &["I(v[7], c) <+ x_5__g * V(v[7], c);"]),
            ("leaf x[0:1](c, v[7]);", &["I(c, v[7]) <+ x_0__g *", "I(c, v[7]) <+ x_1__g *"]),
            // an index below zero: a minus sign is no part of a name
            (
                "leaf x[-1:0](b, c);",
                &["I(b[0], c) <+ x_m1__g * V(b[0], c);", "I(b[1], c) <+ x_0__g * V(b[1], c);"],
            ),
            ("leaf x[-2:-2](v, c);", &["I(v[7], c) <+ x_m2__g * V(v[7], c);"]),
        ] {
            let out = flattened(&rows(inst));
            let top = &out[out.find("module top").unwrap()..];
            for branch in branches {
                assert!(top.contains(branch), "{inst}: {branch}: {top}");
            }
        }
        for (inst, message) in [
            ("leaf x1(a, c);", "the bus 'a' has 3 bits and cannot connect to scalar port 'p'"),
            (
                "leaf x[0:1](a, c);",
                "the bus 'a' has 3 bits and cannot connect to scalar port 'p' of 2 instances: a \
                 bus at a scalar port of an array of instances has one bit for each instance",
            ),
            (
                "leaf x[0:2](c, b);",
                "the bus 'b' has 2 bits and cannot connect to scalar port 'n' of 3 instances",
            ),
            (
                "leaf x[4:4](b, c);",
                "the bus 'b' has 2 bits and cannot connect to scalar port 'p' of 1 instance:",
            ),
            (
                "leaf x[0:1](v, c);",
                "the bus 'v' has 1 bit and cannot connect to scalar port 'p' of 2 instances",
            ),
        ] {
            let error = match CompilationDB::new_virtual(&rows(inst)) {
                Ok(_) => panic!("accepted {inst}"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{inst}: {error}");
            assert_eq!(error.matches("-->").count(), 1, "{inst}: {error}");
            assert!(error.contains(inst), "{inst}: {error}");
        }

        // A connection that is refused is not a port that is left open: a module that
        // selects the bits of its bus port in a loop has one message, not two.
        for conn in ["p, p", "p, q", "p, q[0:1]", "p, {p, p}"] {
            let error = match CompilationDB::new_virtual(&line_in(&format!("line x1({conn});"))) {
                Ok(_) => panic!("accepted {conn}"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains("width mismatch connecting"), "{conn}: {error}");
            assert!(
                !error.contains("\nerror: ") && !error.contains("left open"),
                "{conn}: {error}"
            );
        }
    }

    /// `top(a, b, c)` with `top`, and `mid(p, n)` with `mid`: instantiations of `leaf(p, n)`
    /// (electrical), of `heat(t, n)` (thermal) and of `sense(v, n)`, whose port `v` has the
    /// discipline `voltage`
    fn blocks(top: &str, mid: &str) -> String {
        format!(
            r#"
`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ V(p, n);
endmodule
module heat(t, n);
    inout t, n;
    thermal t, n;
    analog Pwr(t, n) <+ Temp(t, n);
endmodule
module sense(v, n);
    inout v, n;
    voltage v;
    electrical n;
    analog I(n) <+ V(v);
endmodule
module mid(p, n);
    inout p, n;
    electrical p, n;
    {mid}
endmodule
module top(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    thermal t;
    {top}
endmodule
"#
        )
    }

    /// The flattened text of a file whose modules use the nets `undeclared` without a
    /// declaration: the file has one warning for each of them, at a place of the file as
    /// it was written, and no other message
    fn flattened_with_nets(source: &str, undeclared: &[&str]) -> String {
        let db = CompilationDB::new_virtual(source).unwrap();
        let diagnostics = db.compilation_unit().test_diagnostics(&db);
        for net in undeclared {
            let warning = format!("warning[L022]: net '{net}' is not declared in module");
            assert_eq!(diagnostics.matches(&warning).count(), 1, "{net}: {diagnostics}");
        }
        assert_eq!(diagnostics.matches("warning[").count(), undeclared.len(), "{diagnostics}");
        assert!(
            !diagnostics.contains("error") && !diagnostics.contains("__elaborated"),
            "{diagnostics}"
        );
        db.parse(db.compilation_unit().root_file()).tree().syntax().text().to_string()
    }

    /// The text of the module `name` of a flattened file
    fn module_of<'a>(out: &'a str, name: &str) -> &'a str {
        let start = out.find(&format!("module {name}(")).unwrap();
        &out[start..start + out[start..].find("endmodule").unwrap()]
    }

    // "Nets can be used in structural descriptions without being declared. In this case,
    // the net's discipline and domain binding will be determined by discipline resolution"
    // (Verilog-AMS 2023, 3.6.5), and "If all the nets are of the same discipline, no rule
    // is needed; that discipline becomes the resolved discipline of the net." (7.4.1).
    // Before, such a name was refused, and before that it was written into the text of the
    // instance, where it was not found.
    #[test]
    fn a_net_that_is_not_declared_is_a_net() {
        // the instantiations of `top`, the net declarations that are made (each once), and
        // branches of the module
        for (top, nets, branches) in [
            (
                "leaf x1(a, n1), x2(n1, n2);\n    leaf x3(n2, b);",
                &["electrical n1;", "electrical n2;"][..],
                &["I(a, n1) <+ V(a, n1);", "I(n1, n2) <+ V(n1, n2);", "I(n2, b) <+"][..],
            ),
            ("leaf x1(.n(n1), .p(a)), x2(.p(n1), .n(b));", &["electrical n1;"], &["I(a, n1) <+"]),
            // an array of instances has the net at the port of every instance
            (
                "leaf x[0:1](a, n1);\n    leaf y(n1, b);",
                &["electrical n1;"],
                &["I(a, n1) <+ V(a, n1);", "I(n1, b) <+"],
            ),
            // the discipline is that of the ports
            (
                "heat h1(tj, tc), h2(tc, t);",
                &["thermal tj;", "thermal tc;"],
                &["Pwr(tj, tc) <+ Temp(tj, tc);", "Pwr(tc, t) <+"],
            ),
            ("sense s1(vx, a), s2(vx, b);", &["voltage vx;"], &["I(a) <+ V(vx);"]),
            // a net with the name of something in another module
            ("leaf x1(a, p), x2(p, b);", &["electrical p;"], &["I(a, p) <+", "I(p, b) <+"]),
        ] {
            // the names of the nets that are made: the lint names each of them once
            let names: Vec<&str> = nets
                .iter()
                .map(|net| net.rsplit(' ').next().unwrap().trim_end_matches(';'))
                .collect();
            let out = flattened_with_nets(&blocks(top, ""), &names);
            let text = module_of(&out, "top");
            for net in nets {
                assert_eq!(text.matches(net).count(), 1, "{top}: {net}: {text}");
            }
            for branch in branches {
                assert!(text.contains(branch), "{top}: {branch}: {text}");
            }
        }

        // In a module that is instantiated: a net of each instance, and of the module
        let out = flattened_with_nets(
            &blocks("mid m1(a, b), m2(b, c);\n    mid m3(c, far);", "leaf u1(p, x), u2(x, n);"),
            &["x", "far"],
        );
        let top = module_of(&out, "top");
        for net in
            ["electrical m1__x;", "electrical m2__x;", "electrical m3__x;", "electrical far;"]
        {
            assert_eq!(top.matches(net).count(), 1, "{net}: {top}");
        }
        for branch in ["I(a, m1__x) <+", "I(m1__x, b) <+", "I(b, m2__x) <+", "I(m3__x, far) <+"] {
            assert!(top.contains(branch), "{branch}: {top}");
        }
        let mid = module_of(&out, "mid");
        assert_eq!(mid.matches("electrical x;").count(), 1, "{mid}");
        assert!(mid.contains("I(p, x) <+") && mid.contains("I(x, n) <+"), "{mid}");

        // in a concatenation: one net for each name
        let out = flattened_with_nets(&quad("{c, n1, n2, d}, g", "0:3", "inout"), &["n1", "n2"]);
        assert_eq!(quad_nets(&out), "c n1 n2 d g");
        let top = module_of(&out, "top");
        assert_eq!(top.matches("electrical n1;").count(), 1, "{top}");
        assert_eq!(top.matches("electrical n2;").count(), 1, "{top}");

        for (top, message, place) in [
            // "if multiple compatible disciplines are connected to the same net via multiple
            // ports only one discipline can be assigned to that net. This is controlled by
            // the resolveto form of the connect statement" (7.4.1)
            (
                "leaf x1(a, n1);\n    heat h1(n1, t);",
                "'n1' is not declared in module 'top', and the ports that it is connected to \
                 have the disciplines 'electrical' and 'thermal'",
                "heat h1(n1, t);",
            ),
            (
                "sense s1(n1, a);\n    leaf x1(n1, b);",
                "have the disciplines 'voltage' and 'electrical': which of them the net gets \
                 is said by a connect statement with resolveto, and this compiler reads none. \
                 Declare the net",
                "leaf x1(n1, b);",
            ),
        ] {
            let error = match CompilationDB::new_virtual(&blocks(top, "")) {
                Ok(_) => panic!("accepted {top}"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{top}: {error}");
            assert_eq!(error.matches("-->").count(), 1, "{top}: {error}");
            assert!(!error.contains("\nerror: "), "{top}: {error}");
            assert!(error.contains(&format!("|     {place}")), "{top}: {error}");
        }

        // such a net is one net: no bus is made of it
        let error = match CompilationDB::new_virtual(&quad("n1, g", "0:3", "inout")) {
            Ok(_) => panic!("accepted a net at a bus port"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.contains("width mismatch connecting 'n1' (1 net) to bus port 'p' (4 bits)"),
            "{error}"
        );

        // It is a net of the port connections. A module that reads it in its analog block
        // has not declared what it reads: the file is not flattened, and says so.
        let db = CompilationDB::new_virtual(&blocks(
            "leaf x1(a, n1);\n    analog I(n1, b) <+ V(n1, b);",
            "",
        ))
        .unwrap();
        let diagnostics = db.compilation_unit().test_diagnostics(&db);
        assert!(diagnostics.contains("n1") && diagnostics.contains("not found"), "{diagnostics}");
    }

    // "It shall be an error to connect incompatible continuous disciplines together."
    // (Verilog-AMS 2023, 7.4.3). Before, the error was that of a branch in the text of the
    // instance, at a line of the flattened text.
    #[test]
    fn incompatible_disciplines_are_refused_at_the_connection() {
        for (top, mid, message, place) in [
            (
                "leaf x1(a, t);",
                "",
                "'t' has the discipline 'thermal' and port 'n' of module 'leaf' the discipline \
                 'electrical': the two are not compatible",
                "leaf x1(a, t);",
            ),
            (
                "heat h1(.n(b), .t(t));",
                "",
                "'b' has the discipline 'electrical' and port 'n' of module 'heat' the \
                 discipline 'thermal'",
                "heat h1(.n(b), .t(t));",
            ),
            // in a module that is instantiated three times: once
            (
                "mid m1(a, b), m2(b, c), m3(c, a);",
                "heat h1(p, n);",
                "'p' has the discipline 'electrical' and port 't' of module 'heat' the \
                 discipline 'thermal'",
                "heat h1(p, n);",
            ),
        ] {
            let error = match CompilationDB::new_virtual(&blocks(top, mid)) {
                Ok(_) => panic!("accepted {top} {mid}"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{top}: {error}");
            assert_eq!(error.matches(message).count(), 1, "{top}: {error}");
            assert!(error.contains(&format!("|     {place}")), "{top}: {error}");
        }

        // Disciplines that are compatible connect: "electrical and sig_flow_v are
        // compatible disciplines because the nature for potential is same for both
        // disciplines and the nature for flow does not exist in sig_flow_v." (3.11.1)
        let out = flattened(&blocks("sense s1(a, b);", ""));
        assert!(module_of(&out, "top").contains("I(b) <+ V(a);"), "{out}");
    }

    // "If a node is bound only to disciplines which have potential nature only, current
    // contributions to that node are not legal." (Verilog-AMS 2023, 1.3.4): a node that is
    // also bound to a port of a discipline with a flow has the flows of the module of that
    // port. The port is a net of the instance with the discipline of the port, tied to the
    // net that it is connected to. Before, `I(a, v1) <+` was written with the net of the
    // discipline voltage and refused, at a line of the flattened text.
    /// "Any net of continuous discipline can be declared to be ground. [...] This is
    /// compatible with all analog disciplines and can be used to bind a port of an
    /// instantiated module to the reference node." (Verilog-AMS 2023, 1.3.1.1)
    ///
    /// A ground net of the module of an instance keeps its declaration (it lost its
    /// `ground`, and ` x1__g0;` was no declaration). A port of that module that is declared
    /// ground gets a ground net of the instance, and the net that it is connected to is tied
    /// to that one.
    #[test]
    fn a_ground_declaration_in_the_module_of_an_instance() {
        let source = |top: &str| {
            format!(
                r#"`include "disciplines.vams"
module own(p, n);
    inout p, n;
    electrical p, n, g0;
    ground g0;
    analog begin
        I(p, g0) <+ 1m * V(p, g0);
        I(n, g0) <+ 2m * V(n, g0);
    end
endmodule
module tied(p, n);
    inout p, n;
    electrical p, n, g0;
    ground n, g0;
    analog I(p, n) <+ 1m * V(p, n) + 2m * V(p, g0);
endmodule
module heat(p, t);
    inout p, t;
    electrical p;
    thermal t;
    ground t;
    analog I(p) <+ 1m * V(p) * (1.0 + Temp(t));
endmodule
module wide(p, n);
    inout p;
    inout [1:0] n;
    electrical p;
    electrical [1:0] n;
    ground [1:0] n;
    analog I(p, n[0]) <+ 1m * V(p, n[0]) + 2m * V(p, n[1]);
endmodule
module top(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    thermal th;
    {top}
endmodule
"#
            )
        };
        let lines = |out: &str| -> Vec<String> {
            let top = module_of(out, "top");
            top.lines()
                .map(str::trim)
                .filter(|line| line.contains("ground") || line.contains("<+ 0;"))
                .map(str::to_owned)
                .collect()
        };
        // a net of the module of the instance
        let out = flattened(&source("own x1(a, b);"));
        assert_eq!(lines(&out), ["ground x1__g0;"], "{out}");
        // a port and a net in one declaration: the net keeps the declaration, the port has
        // a net of the instance, which b is tied to
        let out = flattened(&source("tied x1(a, b);"));
        assert_eq!(
            lines(&out),
            ["ground x1__g0;", "ground x1__n;", "analog V(x1__n, b) <+ 0;"],
            "{out}"
        );
        assert!(module_of(&out, "top").contains("electrical x1__n;"), "{out}");
        assert!(module_of(&out, "top").contains("V(a, x1__n)"), "{out}");
        // left open, by name and by position
        for open in ["tied x1(.p(a));", "tied x1(a);"] {
            let out = flattened(&source(open));
            assert_eq!(lines(&out), ["ground x1__g0;", "ground x1__n;"], "{out}");
        }
        // of another discipline: the access function of its potential
        let out = flattened(&source("heat x1(a, th);"));
        assert_eq!(lines(&out), ["ground x1__t;", "analog Temp(x1__t, th) <+ 0;"], "{out}");
        assert!(module_of(&out, "top").contains("thermal x1__t;"), "{out}");
        // a bus: every bit
        let out = flattened(&source("wide x1(a, {b, c});"));
        assert_eq!(
            lines(&out),
            ["ground [1:0] x1__n;", "analog V(x1__n[0], c) <+ 0;", "analog V(x1__n[1], b) <+ 0;"],
            "{out}"
        );
        // two instances: each has its own
        let out = flattened(&source("tied x1(a, b), x2(a, c);"));
        assert_eq!(
            lines(&out),
            [
                "ground x1__g0;",
                "ground x2__g0;",
                "ground x1__n;",
                "analog V(x1__n, b) <+ 0;",
                "ground x2__n;",
                "analog V(x2__n, c) <+ 0;"
            ],
            "{out}"
        );
    }

    #[test]
    fn a_port_with_a_flow_at_a_net_without_one() {
        let source = |disciplines: &str, top: &str| {
            format!(
                r#"`include "disciplines.vams"
{disciplines}
module leaf(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ 1m * V(p, n);
endmodule
module bus2(d, c);
    inout [1:0] d;
    inout c;
    electrical [1:0] d;
    electrical c;
    genvar i;
    analog begin
        I(d[1], c) <+ 1m * V(d[1], c);
        for (i = 0; i < 1; i = i + 1)
            I(d[i], c) <+ 2m * V(d[i], c);
    end
endmodule
module spring(p, n);
    inout p, n;
    rotational p, n;
    analog Tau(p, n) <+ 2.0 * Theta(p, n);
endmodule
module sense(p, n);
    input p;
    output n;
    voltage p, n;
    leaf u1(p, n);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    {top}
endmodule
"#
            )
        };
        // the last lines of the module top: the nets of the ports and their ties
        let tail = |out: &str, lines: usize| {
            let text = module_of(out, "top").trim_end();
            let all: Vec<&str> = text.lines().collect();
            all[all.len() - lines..].join("\n")
        };

        let out = flattened(&source("", "voltage v1;\n    leaf x1(a, v1), x2(.p(v1), .n(b));"));
        let top = module_of(&out, "top");
        assert!(top.contains("analog I(a, x1__n) <+ 1m * V(a, x1__n);"), "{out}");
        assert!(top.contains("analog I(x2__p, b) <+ 1m * V(x2__p, b);"), "{out}");
        assert_eq!(
            tail(&out, 4),
            "electrical x1__n;\nanalog V(x1__n, v1) <+ 0;\nelectrical x2__p;\nanalog \
             V(x2__p, v1) <+ 0;",
            "{out}"
        );
        // the ports of the module sense have no flow: its own nets are ports of its instance
        let sense = module_of(&out, "sense");
        assert!(sense.contains("analog I(u1__p, u1__n) <+ 1m * V(u1__p, u1__n);"), "{out}");
        assert!(sense.contains("electrical u1__p;\nanalog V(u1__p, p) <+ 0;"), "{out}");

        // they follow the nets of the module where those are declared below the instance
        let out = flattened(&source("", "leaf x1(a, v1);\n    voltage v1;"));
        assert_eq!(tail(&out, 3), "voltage v1;\nelectrical x1__n;\nanalog V(x1__n, v1) <+ 0;");

        // through a module with ports of the discipline voltage: its nets are those of top
        let out =
            flattened(&source("", "electrical e1;\n    sense x1(a, e1);\n    leaf x2(e1, b);"));
        let top = module_of(&out, "top");
        assert!(top.contains("I(x1__u1__p, x1__u1__n) <+ 1m * V(x1__u1__p, x1__u1__n);"), "{out}");
        assert!(top.contains("analog I(e1, b) <+ 1m * V(e1, b);"), "{out}");
        assert_eq!(
            tail(&out, 4),
            "electrical x1__u1__p;\nanalog V(x1__u1__p, a) <+ 0;\nelectrical \
             x1__u1__n;\nanalog V(x1__u1__n, e1) <+ 0;",
            "{out}"
        );

        // a bus: the bus of the port, with its range, and a bit that a genvar selects
        let out = flattened(&source("", "voltage [0:1] w;\n    bus2 x1(w, b);"));
        let top = module_of(&out, "top");
        assert!(top.contains("I(x1__d[1], b) <+ 1m * V(x1__d[1], b);"), "{out}");
        assert!(top.contains("I(x1__d[x1__i], b) <+ 2m * V(x1__d[x1__i], b);"), "{out}");
        assert_eq!(
            tail(&out, 3),
            "electrical [1:0] x1__d;\nanalog V(x1__d[0], w[1]) <+ 0;\nanalog V(x1__d[1], \
             w[0]) <+ 0;",
            "{out}"
        );
        // a concatenation with a net that has a flow, and a bit that an operator selects:
        // the tie is to the bit that the index says
        let out = flattened(&source("", "voltage [0:1] w;\n    bus2 x1({w[1 << 0], a}, b);"));
        assert_eq!(
            tail(&out, 3),
            "electrical [1:0] x1__d;\nanalog V(x1__d[0], a) <+ 0;\nanalog V(x1__d[1], w[1]) <+ 0;",
            "{out}"
        );
        // the scalar port of an array of instances
        let out = flattened(&source("", "voltage [0:1] w;\n    leaf x[0:1](w, b);"));
        assert_eq!(
            tail(&out, 4),
            "electrical x_0__p;\nanalog V(x_0__p, w[0]) <+ 0;\nelectrical x_1__p;\nanalog \
             V(x_1__p, w[1]) <+ 0;",
            "{out}"
        );

        // names that are escaped identifiers
        let out = flattened(&source("", "voltage \\v+1 ;\n    leaf \\x.1 (a, \\v+1 );"));
        assert!(
            module_of(&out, "top").contains("I(a, \\x.1__n ) <+ 1m * V(a, \\x.1__n );"),
            "{out}"
        );
        assert_eq!(tail(&out, 2), "electrical \\x.1__n ;\nanalog V(\\x.1__n , \\v+1 ) <+ 0;");

        // another nature: its access function
        let angle = "discipline angle_only\n    potential Angle;\nenddiscipline";
        let out =
            flattened(&source(angle, "angle_only t1;\n    rotational r1;\n    spring s1(r1, t1);"));
        assert!(
            module_of(&out, "top").contains("Tau(r1, s1__n) <+ 2.0 * Theta(r1, s1__n);"),
            "{out}"
        );
        assert_eq!(tail(&out, 2), "rotational s1__n;\nanalog Theta(s1__n, t1) <+ 0;", "{out}");

        // nets with a flow, and nets of a module without a potential-only net, are as before
        for top in [
            "electrical e1;\n    leaf x1(a, e1), x2(e1, b);",
            "leaf x1(a, undeclared), x2(undeclared, b);",
            "electrical [0:1] w;\n    bus2 x1(w, b);",
        ] {
            let db = CompilationDB::new_virtual(&source("", top)).unwrap();
            let out =
                db.parse(db.compilation_unit().root_file()).tree().syntax().text().to_string();
            assert!(!module_of(&out, "top").contains("<+ 0;"), "{out}");
        }
    }

    // What cannot be connected is said with its place in the file as it was written, as
    // the other messages of the compiler are. The first one has no "error: " in front:
    // who prints it writes that.
    #[test]
    fn port_connection_refusals_have_their_place() {
        let refused = |conn: &str| match CompilationDB::new_virtual(&quad(conn, "0:3", "inout")) {
            Ok(_) => panic!("accepted {conn}"),
            Err(error) => error.to_string(),
        };
        assert_eq!(
            refused("{c, d}, g"),
            "width mismatch connecting '{c, d}' (2 nets) to bus port 'p' (4 bits)\n   \
             --> /root.va:22:16\n   |\n22 |     quad child({c, d}, g);\n   |                \
             ^^^^^^"
        );
        // two connections that cannot be made: each at its place
        assert_eq!(
            refused("{c, d}, {a}"),
            "width mismatch connecting '{c, d}' (2 nets) to bus port 'p' (4 bits)\n   \
             --> /root.va:22:16\n   |\n22 |     quad child({c, d}, {a});\n   |                \
             ^^^^^^\nerror: the concatenation '{a}' has 4 nets and cannot connect to scalar \
             port 's'\n   --> /root.va:22:24\n   |\n22 |     quad child({c, d}, {a});\n   \
             |                        ^^^"
        );
        // a part-select, on the second line of the list
        assert_eq!(
            refused(".s(g),\n        .p(a[0:2])"),
            "width mismatch connecting 'a[0:2]' (3 nets) to bus port 'p' (4 bits)\n   --> \
             /root.va:23:12\n   \
             |\n23 |         .p(a[0:2]));\n   |            ^^^^^^"
        );
    }

    // "The port access function accesses the flow into a port of a module." (Verilog-AMS
    // 2023, 5.4.3) In the module that is flattened the branches of an instance are at the
    // net that its port is connected to, beside the other branches there. So a port of an
    // instance whose flow the module of the instance reads is a net of the instance, a
    // branch with a potential of zero leads to it from the net that the port is connected
    // to, and the flow into the port is the flow of that branch: in `I(<p>)` and in a
    // branch that is declared for the port. No flow enters at a port that is left open.
    // The port of an instance in a port access function is refused by the standard: "the
    // port reference many not use hierarchical specifications, i.e., it must be a declared
    // port of the module in which the port access function is used" (5.5.1).
    #[test]
    fn the_flow_into_a_port_of_an_instance() {
        let leaf = |stmts: &str, decls: &str| {
            format!(
                "`include \"disciplines.vams\"\nmodule leaf(p, q);\n    inout p, q;\n    \
                 electrical p, q;\n    {decls}\n    real ip;\n    analog begin\n        \
                 I(p, q) <+ V(p, q);\n        {stmts}\n    end\nendmodule\n"
            )
        };
        let top = |insts: &str, stmts: &str| {
            format!(
                "module top(a, b);\n    inout a, b;\n    electrical a, b;\n    real x;\n    \
                 {insts}\n    analog begin\n        I(a, b) <+ V(a, b);\n        \
                 {stmts}\n    end\nendmodule\n"
            )
        };
        let refused = |source: String| match CompilationDB::new_virtual(&source) {
            Ok(_) => panic!("accepted {source}"),
            Err(error) => error.to_string(),
        };
        let tail = |out: &str, lines: usize| {
            let top = module_of(out, "top");
            let all: Vec<&str> = top.lines().filter(|line| !line.trim().is_empty()).collect();
            all[all.len() - lines..].join("\n")
        };

        // the module of the instance reads the flow into its port
        let out = flattened(&(leaf("ip = I(<p>);", "") + &top("leaf x1(a, b);", "")));
        assert!(module_of(&out, "top").contains("x1__ip = I(x1__flow__p);"), "{out}");
        assert_eq!(
            tail(&out, 3),
            "electrical x1__p;\nbranch (a, x1__p) x1__flow__p;\nanalog V(x1__flow__p) <+ 0;"
        );
        // the other port is the net that it is connected to, as before
        assert!(module_of(&out, "top").contains("I(x1__p, b) <+ V(x1__p, b);"), "{out}");
        // on its own the module is what it was
        assert!(module_of(&out, "leaf").contains("ip = I(<p>);"), "{out}");

        // with white space and a comment in it, and twice
        let reads = "ip = I ( < p /* the port */ > ) + I(<p>);";
        let out = flattened(&(leaf(reads, "") + &top("leaf x1(a, b);", "")));
        let twice = "x1__ip = I ( x1__flow__p ) + I(x1__flow__p);";
        assert!(module_of(&out, "top").contains(twice), "{out}");
        assert_eq!(out.matches("branch (a, x1__p) x1__flow__p;").count(), 1, "{out}");

        // branches that the module declares for the port are that branch
        let decls = "branch (<q>) pq, pr;";
        let out = flattened(&(leaf("ip = I(pq) - I(pr);", decls) + &top("leaf x1(a, b);", "")));
        assert!(module_of(&out, "top").contains("x1__ip = I(x1__flow__q) - I(x1__flow__q);"));
        assert!(!module_of(&out, "top").contains("pq"), "{out}");
        assert_eq!(
            tail(&out, 3),
            "electrical x1__q;\nbranch (b, x1__q) x1__flow__q;\nanalog V(x1__flow__q) <+ 0;"
        );

        // two instances, and an instance of an array: each has its own
        let out =
            flattened(&(leaf("ip = I(<p>);", "") + &top("leaf x1(a, b); leaf y[0:1](b, a);", "")));
        for branch in [
            "branch (a, x1__p) x1__flow__p;",
            "branch (b, y_0__p) y_0__flow__p;",
            "branch (b, y_1__p) y_1__flow__p;",
        ] {
            assert_eq!(out.matches(branch).count(), 1, "{branch}: {out}");
        }

        // a port that is left open: no flow enters there
        let out = flattened(
            &(leaf("ip = I(<q>) + I(pq);", "branch (<q>) pq;") + &top("leaf x1(a);", "")),
        );
        assert!(module_of(&out, "top").contains("x1__ip = (0.0) + (0.0);"), "{out}");
        assert!(!module_of(&out, "top").contains("flow__"), "{out}");

        // the name of such a branch is that of a variable of a named block as well
        let stmts = "begin : blk real pq; pq = 2.0; ip = abs(pq); end ip = ip + I(pq);";
        let out = flattened(&(leaf(stmts, "branch (<q>) pq;") + &top("leaf x1(a);", "")));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("x1__ip = abs(pq); end x1__ip = x1__ip + (0.0);"), "{out}");
        // a path to such a branch
        let source = leaf("", "branch (<q>) pq;") + &top("leaf x1(a);", "x = I(x1.pq);");
        assert_eq!(
            refused(source),
            "path 'x1.pq': 'pq' is a branch of the port 'q' of an instance, and that port is \
             left open: no flow enters there, and a path to such a branch is not supported"
        );

        // a name of the module that the branch would have
        let decls = "real flow__p;";
        let out = flattened(&(leaf("ip = I(<p>);", decls) + &top("leaf x1(a, b);", "")));
        assert!(module_of(&out, "top").contains("x1__ip = I(x1__flow__p_);"), "{out}");

        // connections by name, a net that is declared ground, and both ports at one net
        let out = flattened(&(leaf("ip = I(<p>);", "") + &top("leaf x1(.q(b), .p(a));", "")));
        assert!(out.contains("branch (a, x1__p) x1__flow__p;"), "{out}");
        let insts = "electrical gnd; ground gnd; leaf x1(gnd, b);";
        let out = flattened(&(leaf("ip = I(<p>);", "") + &top(insts, "")));
        assert_eq!(
            tail(&out, 3),
            "electrical x1__p;\nbranch (gnd, x1__p) x1__flow__p;\nanalog V(x1__flow__p) <+ 0;"
        );
        let out = flattened(&(leaf("ip = I(<p>) + I(<q>);", "") + &top("leaf x1(a, a);", "")));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("I(x1__p, x1__q) <+ V(x1__p, x1__q);"), "{out}");
        assert!(top_text.contains("x1__ip = I(x1__flow__p) + I(x1__flow__q);"), "{out}");
        assert_eq!(
            tail(&out, 6),
            "electrical x1__p;\nbranch (a, x1__p) x1__flow__p;\nanalog V(x1__flow__p) <+ 0;\n\
             electrical x1__q;\nbranch (a, x1__q) x1__flow__q;\nanalog V(x1__flow__q) <+ 0;"
        );

        // an escaped name
        let escaped = leaf("ip = I(<p>);", "")
            .replace("I(<p>)", "I(<\\p+ >)")
            .replace("I(p, q) <+ V(p, q)", "I(\\p+ , q) <+ V(\\p+ , q)")
            .replace("p, q", "\\p+ , q");
        let out = flattened(&(escaped + &top("leaf x1(a, b);", "")));
        assert!(module_of(&out, "top").contains("x1__ip = I(\\x1__flow__p+ );"), "{out}");
        assert_eq!(
            tail(&out, 3),
            "electrical \\x1__p+ ;\nbranch (a, \\x1__p+ ) \\x1__flow__p+ ;\n\
             analog V(\\x1__flow__p+ ) <+ 0;"
        );

        // another discipline: the access functions are those of the port
        let thermal = leaf("ip = Pwr(<p>);", "")
            .replace("electrical p, q;", "electrical q; thermal p;")
            .replace("I(p, q) <+ V(p, q);", "Pwr(p) <+ Temp(p); I(q) <+ V(q);");
        let out = flattened(&(thermal + &top("thermal t; leaf x1(t, b);", "Pwr(t) <+ Temp(t);")));
        assert!(module_of(&out, "top").contains("x1__ip = Pwr(x1__flow__p);"), "{out}");
        assert_eq!(
            tail(&out, 3),
            "thermal x1__p;\nbranch (t, x1__p) x1__flow__p;\nanalog Temp(x1__flow__p) <+ 0;"
        );

        // a port of the module that has the instance, left open there, at such a port
        let mid = "module mid(p, q, r);\n    inout p, q, r;\n    electrical p, q, r;\n    \
                   leaf x(r, q);\n    analog I(p, q) <+ V(p, q);\nendmodule\n";
        let out = flattened(&(leaf("ip = I(<p>);", "") + mid + &top("mid y1(a, b);", "")));
        assert!(module_of(&out, "top").contains("y1__x__ip = I(y1__x__flow__p);"), "{out}");
        assert_eq!(
            tail(&out, 3),
            "electrical y1__x__p;\nbranch (y1__open__r, y1__x__p) y1__x__flow__p;\n\
             analog V(y1__x__flow__p) <+ 0;"
        );

        // "Potential and flow access for named and unnamed branches (including port
        // branches) can be done hierarchically." (6.7.1)
        let stmts = "x = I(x1.pq);";
        let out =
            flattened(&(leaf("ip = I(pq);", "branch (<q>) pq;") + &top("leaf x1(a, b);", stmts)));
        assert!(module_of(&out, "top").contains("x = I(x1__flow__q);"), "{out}");

        // A path to the port, in the module that has the instance: "a new unnamed branch
        // is created in the module containing the access function call" (5.5.4). It is at
        // the net that the port is connected to, and its flow does not enter the instance.
        let stmts = "I(x1.p, b) <+ V(a, b); x = V(x1.p) + I(x1.p, x1.q);";
        let out = flattened(&(leaf("ip = I(<p>);", "") + &top("leaf x1(a, b);", stmts)));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("I(a, b) <+ V(a, b); x = V(a) + I(a, b);"), "{out}");
        assert!(top_text.contains("I(x1__p, b) <+ V(x1__p, b);"), "{out}");

        // a port that the module of the instance declares ground: the flow of a branch
        // into the reference node is not what the instance takes there
        assert_eq!(
            refused(leaf("ip = I(<p>);", "ground p;") + &top("leaf x1(a, b);", "")),
            "module 'leaf' has the flow into 'p' (<p>), which that module declares ground, \
             and module 'top' has an instance of it: such a flow is not supported in an \
             instance\n   --> /root.va:16:5\n   |\n16 |     leaf x1(a, b);\n   |     \
             ^^^^^^^^^^^^^^"
        );
        // a port whose discipline has no potential: the branch into it cannot be written
        let flow_only = leaf("ip = I(<p>);", "")
            .replace(
                "module leaf",
                "discipline flow_only\n    flow Current;\nenddiscipline\nmodule leaf",
            )
            .replace("electrical p, q;", "electrical q; flow_only p;")
            .replace("I(p, q) <+ V(p, q);", "I(q) <+ V(q);");
        assert_eq!(
            refused(flow_only + &top("leaf x1(a, b);", "")),
            "module 'leaf' has the flow into 'p' (<p>), which is no port of it that is one \
             net with a potential, and module 'top' has an instance of it: such a flow is not \
             supported in an instance\n   --> /root.va:19:5\n   |\n19 |     leaf x1(a, b);\n   \
             |     ^^^^^^^^^^^^^^"
        );

        // the module that has the instance names the port of the instance
        assert_eq!(
            refused(leaf("", "") + &top("leaf x1(a, b);", "x = I(<x1.p>);")),
            "the flow into the port of an instance ('<x1.p>'): a port access function has a \
             port of the module that it is in\n   --> /root.va:19:15\n   |\n19 |         x = \
             I(<x1.p>);\n   |               ^^^^^^"
        );
        // the flow into a port of the module that has the instance is its own
        let source = leaf("", "") + &top("leaf x1(a, b);", "x = I(<a>);");
        let db = CompilationDB::new_virtual(&source).unwrap();
        assert_eq!(db.compilation_unit().test_diagnostics(&db), "");
        // and the module that reads the flow into its port is compiled on its own
        let db = CompilationDB::new_virtual(&leaf("ip = I(<p>);", "")).unwrap();
        assert_eq!(db.compilation_unit().test_diagnostics(&db), "");
    }

    // The flow into a bit of a bus port of an instance: `I(<d[1]>)` in a module that
    // another module has an instance of ("analog_port_reference ::= port_identifier |
    // port_identifier [ constant_expression ] | ...", Verilog-AMS 2023, Syntax 5-3). The bus
    // port is a bus of the instance, and each bit whose flow is read is behind a branch
    // with a potential of zero, as a port whose flow is read is. An index that is no
    // integer literal has its value where the body is lowered: every bit is behind such a
    // branch then, and the flow is that of the branch whose bit the index is.
    #[test]
    fn the_flow_into_a_bit_of_a_bus_port_of_an_instance() {
        let leaf = |range: &str, stmts: &str| {
            format!(
                "`include \"disciplines.vams\"\nmodule leaf(d, o);\n    inout {range} d;\n    \
                 inout o;\n    electrical {range} d;\n    electrical o;\n    genvar i;\n    \
                 real ip;\n    analog begin\n        {stmts}\n    end\nendmodule\n"
            )
        };
        let top = |insts: &str, stmts: &str| {
            format!(
                "module top(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    \
                 electrical [0:1] w;\n    real x;\n    {insts}\n    analog begin\n        \
                 I(a, b) <+ V(a, b);\n        {stmts}\n    end\nendmodule\n"
            )
        };
        let refused = |source: String| match CompilationDB::new_virtual(&source) {
            Ok(_) => panic!("accepted {source}"),
            Err(error) => error.to_string(),
        };
        let tail = |out: &str, lines: usize| {
            let top = module_of(out, "top");
            let all: Vec<&str> = top.lines().filter(|line| !line.trim().is_empty()).collect();
            all[all.len() - lines..].join("\n")
        };

        // one bit is read: that bit is behind a branch, the other is tied as before
        let stmts = "I(d[0], d[1]) <+ V(d[0], d[1]); ip = I(<d[0]>);";
        let out = flattened(&(leaf("[0:1]", stmts) + &top("leaf x1({a, b}, c);", "")));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("x1__ip = I(x1__flow__d__0);"), "{out}");
        assert!(top_text.contains("I(x1__d[0], x1__d[1]) <+ V(x1__d[0], x1__d[1]);"), "{out}");
        assert_eq!(
            tail(&out, 4),
            "electrical [0:1] x1__d;\nbranch (a, x1__d[0]) x1__flow__d__0;\n\
             analog V(x1__flow__d__0) <+ 0;\nanalog V(x1__d[1], b) <+ 0;"
        );
        // on its own the module is what it was
        assert!(module_of(&out, "leaf").contains("ip = I(<d[0]>);"), "{out}");

        // with white space and a comment in it, twice, and both bits
        let stmts = "ip = I ( < d /* the bus */ [ 1 ] > ) + I(<d[1]>) - I(<d[0]>);";
        let out = flattened(&(leaf("[0:1]", stmts) + &top("leaf x1(w, c);", "")));
        let reads = "x1__ip = I ( x1__flow__d__1 ) + I(x1__flow__d__1) - I(x1__flow__d__0);";
        assert!(module_of(&out, "top").contains(reads), "{out}");
        assert_eq!(
            tail(&out, 5),
            "electrical [0:1] x1__d;\nbranch (w[0], x1__d[0]) x1__flow__d__0;\n\
             analog V(x1__flow__d__0) <+ 0;\nbranch (w[1], x1__d[1]) x1__flow__d__1;\n\
             analog V(x1__flow__d__1) <+ 0;"
        );

        // an index that is no integer literal: a genvar of a loop, a constant expression
        let stmts = "for (i = 0; i < 2; i = i + 1) ip = ip + I(<d[i]>); ip = ip + I(<d[2 - 1]>);";
        let out = flattened(&(leaf("[0:1]", stmts) + &top("leaf x1({b, a}, c);", "")));
        let top_text = module_of(&out, "top");
        let by_genvar = "x1__ip = x1__ip + ((x1__i) == 0 ? I(x1__flow__d__0) : ((x1__i) == 1 ? \
                         I(x1__flow__d__1) : 0.0));";
        assert!(top_text.contains(by_genvar), "{out}");
        let by_expression = "x1__ip = x1__ip + ((2 - 1) == 0 ? I(x1__flow__d__0) : ((2 - 1) == 1 \
                             ? I(x1__flow__d__1) : 0.0));";
        assert!(top_text.contains(by_expression), "{out}");
        assert_eq!(
            tail(&out, 5),
            "electrical [0:1] x1__d;\nbranch (b, x1__d[0]) x1__flow__d__0;\n\
             analog V(x1__flow__d__0) <+ 0;\nbranch (a, x1__d[1]) x1__flow__d__1;\n\
             analog V(x1__flow__d__1) <+ 0;"
        );

        // a range that falls and starts below zero: the name of a branch has no minus
        let stmts = "ip = I(<d[-1]>); for (i = -1; i < 1; i = i + 1) ip = ip + I(<d[i]>);";
        let out = flattened(&(leaf("[0:-1]", stmts) + &top("leaf x1({a, b}, c);", "")));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("x1__ip = I(x1__flow__d__m1);"), "{out}");
        let reads = "x1__ip = x1__ip + ((x1__i) == (-1) ? I(x1__flow__d__m1) : ((x1__i) == 0 ? \
                     I(x1__flow__d__0) : 0.0));";
        assert!(top_text.contains(reads), "{out}");
        assert_eq!(
            tail(&out, 5),
            "electrical [0:-1] x1__d;\nbranch (b, x1__d[-1]) x1__flow__d__m1;\n\
             analog V(x1__flow__d__m1) <+ 0;\nbranch (a, x1__d[0]) x1__flow__d__0;\n\
             analog V(x1__flow__d__0) <+ 0;"
        );

        // the bit below zero alone: the other one is tied as before
        let out = flattened(&(leaf("[0:-1]", "ip = I(<d[-1]>);") + &top("leaf x1(w, c);", "")));
        assert_eq!(
            tail(&out, 4),
            "electrical [0:-1] x1__d;\nbranch (w[1], x1__d[-1]) x1__flow__d__m1;\n\
             analog V(x1__flow__d__m1) <+ 0;\nanalog V(x1__d[0], w[0]) <+ 0;"
        );

        // a port that is left open: no flow enters at its bits
        let stmts = "ip = I(<d[1]>); for (i = 0; i < 2; i = i + 1) ip = ip + I(<d[i]>);";
        let out = flattened(&(leaf("[0:1]", stmts) + &top("leaf x1(.o(c));", "")));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("x1__ip = (0.0);"), "{out}");
        let reads = "x1__ip = x1__ip + ((x1__i) == 0 ? 0.0 : ((x1__i) == 1 ? 0.0 : 0.0));";
        assert!(top_text.contains(reads), "{out}");
        assert!(!top_text.contains("flow__"), "{out}");
        assert_eq!(tail(&out, 1), "electrical [0:1] x1__d;");

        // two instances and an array of instances: each has its own
        let stmts = "ip = I(<d[1]>);";
        let insts = "leaf x1(w, c); leaf y[0:1]({a, b}, c);";
        let out = flattened(&(leaf("[0:1]", stmts) + &top(insts, "")));
        for branch in [
            "branch (w[1], x1__d[1]) x1__flow__d__1;",
            "branch (b, y_0__d[1]) y_0__flow__d__1;",
            "branch (b, y_1__d[1]) y_1__flow__d__1;",
        ] {
            assert_eq!(out.matches(branch).count(), 1, "{branch}: {out}");
        }

        // the name of the branch avoids a name of the module
        let stmts = "begin : flow__d__1 real k; k = 1.0; end ip = I(<d[1]>);";
        let out = flattened(&(leaf("[0:1]", stmts) + &top("leaf x1(w, c);", "")));
        assert!(module_of(&out, "top").contains("x1__ip = I(x1__flow__d__1_);"), "{out}");
        assert!(out.contains("branch (w[1], x1__d[1]) x1__flow__d__1_;"), "{out}");

        // a path into the instance to a bit that is read is the net outside of it, as for
        // a port (5.5.4); to a bit that is not read it is what it was
        let stmts = "ip = I(<d[1]>);";
        let paths = "I(x1.d[1], c) <+ V(x1.d[1], c); x = V(x1.d[0]);";
        let out = flattened(&(leaf("[0:1]", stmts) + &top("leaf x1({a, b}, c);", paths)));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("I(b, c) <+ V(b, c); x = V(x1__d[0]);"), "{out}");

        // an instance in an instance: the bit of the inner one is behind its branch, at
        // the bus of the outer one
        let mid =
            "module mid(e, o);\n    inout [0:1] e;\n    inout o;\n    electrical [0:1] e;\n    \
                   electrical o;\n    leaf x(e, o);\nendmodule\n";
        let out = flattened(&(leaf("[0:1]", stmts) + mid + &top("mid y1({a, b}, c);", "")));
        assert!(module_of(&out, "top").contains("y1__x__ip = I(y1__x__flow__d__1);"), "{out}");
        assert_eq!(out.matches("branch (b, y1__x__d[1]) y1__x__flow__d__1;").count(), 1, "{out}");

        // a thermal bus port: the access functions of its discipline
        let heat = "`include \"disciplines.vams\"\nmodule heat(t, o);\n    inout [0:1] t;\n    \
                    inout o;\n    thermal [0:1] t;\n    electrical o;\n    analog begin\n        \
                    Pwr(t[0], t[1]) <+ Temp(t[0], t[1]);\n        I(o) <+ Pwr(<t[1]>);\n    \
                    end\nendmodule\n";
        let top_heat =
            "module top(c);\n    inout c;\n    electrical c;\n    thermal [0:1] th;\n    \
                        heat x1(th, c);\nendmodule\n";
        let out = flattened(&(heat.to_owned() + top_heat));
        assert!(module_of(&out, "top").contains("I(c) <+ Pwr(x1__flow__t__1);"), "{out}");
        assert_eq!(
            tail(&out, 4),
            "thermal [0:1] x1__t;\nanalog Temp(x1__t[0], th[0]) <+ 0;\n\
             branch (th[1], x1__t[1]) x1__flow__t__1;\nanalog Temp(x1__flow__t__1) <+ 0;"
        );

        // a bus port that the module declares ground, and one without a potential
        let grounded = "`include \"disciplines.vams\"\nmodule leaf(d, o);\n    inout [0:1] d;\n    \
                        inout o;\n    electrical [0:1] d;\n    electrical o;\n    ground [0:1] d;\n    \
                        analog I(o) <+ I(<d[1]>);\nendmodule\n";
        let error = refused(grounded.to_owned() + &top("leaf x1(w, c);", ""));
        let said = "module 'leaf' has the flow into 'd' (<d>), which that module declares \
                    ground, and module 'top' has an instance of it: such a flow is not supported \
                    in an instance";
        assert!(error.contains(said), "{error}");
        let no_potential = "`include \"disciplines.vams\"\nmodule leaf(d, o);\n    \
                            inout [0:1] d;\n    inout o;\n    current [0:1] d;\n    electrical o;\n    \
                            analog I(o) <+ I(<d[1]>);\nendmodule\n";
        let top_current =
            "module top(c);\n    inout c;\n    electrical c;\n    current [0:1] w;\n    \
                           leaf x1(w, c);\nendmodule\n";
        let error = refused(no_potential.to_owned() + top_current);
        let said = "module 'leaf' has the flow into 'd' (<d>), which is no port of it that is \
                    one net with a potential, and module 'top' has an instance of it: such a flow \
                    is not supported in an instance";
        assert!(error.contains(said), "{error}");

        // the module that is flattened reads the flow into a bit of its own bus port: as
        // it is written
        let own = "module top(t, c);\n    inout [0:1] t;\n    inout c;\n    electrical [0:1] t;\n    \
                   electrical c;\n    genvar k;\n    leaf x1(t, c);\n    analog begin\n        \
                   I(c) <+ I(<t[1]>);\n        for (k = 0; k < 2; k = k + 1) I(c) <+ I(<t[k]>);\n    \
                   end\nendmodule\n";
        let out = flattened(&(leaf("[0:1]", "ip = I(<d[1]>);") + own));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("I(c) <+ I(<t[1]>);"), "{out}");
        assert!(top_text.contains("I(c) <+ I(<t[k]>);"), "{out}");
        assert!(top_text.contains("branch (t[1], x1__d[1]) x1__flow__d__1;"), "{out}");

        // a bus port with an escaped name
        let escaped = "`include \"disciplines.vams\"\nmodule leaf(\\d+ , o);\n    \
                       inout [0:1] \\d+ ;\n    inout o;\n    electrical [0:1] \\d+ ;\n    \
                       electrical o;\n    analog begin\n        \
                       I(\\d+ [0], \\d+ [1]) <+ V(\\d+ [0], \\d+ [1]);\n        \
                       I(o) <+ I(<\\d+ [1]>);\n    end\nendmodule\n";
        let out = flattened(&(escaped.to_owned() + &top("leaf x1({a, b}, c);", "")));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("I(c) <+ I(\\x1__flow__d+__1 );"), "{out}");
        assert!(out.contains("branch (b, \\x1__d+ [1]) \\x1__flow__d+__1 ;"), "{out}");

        // the bit of a bus port of an instance by a path stays refused (5.5.1)
        let error =
            refused(leaf("[0:1]", "ip = 0.0;") + &top("leaf x1(w, c);", "x = I(<x1.d[1]>);"));
        assert!(error.contains("x1.d"), "{error}");

        // The branch of a bus port (`branch (<d>) pd;`, 3.12.1: "A port branch is a vector
        // branch if the port identifier is a vector port."). The flow of an element is the
        // flow into its bit: `I(pd[k])` is written as `I(<d[bit]>)` is for the bit of that
        // element, the bits behind a branch are those that it would have with `I(<d[bit]>)`,
        // and the declaration is not written. (Before, the module was refused as the
        // module of an instance for its vector branch.)
        let with_branch = |range: &str, decl: &str, stmts: &str| {
            leaf(range, stmts).replace("    genvar i;\n", &format!("    genvar i;\n    {decl}\n"))
        };
        // one element is read: its bit is behind a branch, the other is tied as before
        let stmts = "I(d[0], d[1]) <+ V(d[0], d[1]); ip = I(pd[0]);";
        let source = with_branch("[0:1]", "branch (<d>) pd;", stmts);
        let out = flattened(&(source + &top("leaf x1({a, b}, c);", "")));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("x1__ip = I(x1__flow__d__0);"), "{out}");
        assert_eq!(
            tail(&out, 4),
            "electrical [0:1] x1__d;\nbranch (a, x1__d[0]) x1__flow__d__0;\n\
             analog V(x1__flow__d__0) <+ 0;\nanalog V(x1__d[1], b) <+ 0;"
        );
        assert!(!top_text.contains("pd") && !top_text.contains("branch (<"), "{out}");
        // on its own the module is what it was
        assert!(module_of(&out, "leaf").contains("branch (<d>) pd;"), "{out}");
        assert!(module_of(&out, "leaf").contains("ip = I(pd[0]);"), "{out}");

        // Element 0 is the leftmost bit of the port as it is declared, and with a range on
        // the name the leftmost index is: `pd[8]` of `pd[7:8]` is the bit -1 of `[0:-1]`.
        // Two names of one declaration, and the port access function beside them.
        let stmts = "ip = I(pd[8]) + I(pe[1]) - I(<d[-1]>);";
        let source = with_branch("[0:-1]", "branch (<d>) pd[7:8], pe;", stmts);
        let out = flattened(&(source + &top("leaf x1(w, c);", "")));
        let reads = "x1__ip = I(x1__flow__d__m1) + I(x1__flow__d__m1) - I(x1__flow__d__m1);";
        assert!(module_of(&out, "top").contains(reads), "{out}");
        assert_eq!(
            tail(&out, 4),
            "electrical [0:-1] x1__d;\nbranch (w[1], x1__d[-1]) x1__flow__d__m1;\n\
             analog V(x1__flow__d__m1) <+ 0;\nanalog V(x1__d[0], w[0]) <+ 0;"
        );

        // An index that is no integer literal: every bit is behind a branch, and the flow is
        // that of the branch whose element the index is. In a port whose range falls,
        // element 0 is the bit 1.
        let stmts = "for (i = 0; i < 2; i = i + 1) ip = ip + I(pd[i]); ip = ip + I(pd[2 - 1]);";
        let source = with_branch("[1:0]", "branch (<d>) pd;", stmts);
        let out = flattened(&(source + &top("leaf x1({b, a}, c);", "")));
        let top_text = module_of(&out, "top");
        for arm in [
            "(x1__i) == 0 ? I(x1__flow__d__1) :",
            "(x1__i) == 1 ? I(x1__flow__d__0) :",
            "(2 - 1) == 0 ? I(x1__flow__d__1) :",
            "(2 - 1) == 1 ? I(x1__flow__d__0) :",
        ] {
            assert_eq!(top_text.matches(arm).count(), 1, "{arm}: {out}");
        }
        assert!(!top_text.contains("pd"), "{out}");
        assert_eq!(
            tail(&out, 5),
            "electrical [1:0] x1__d;\nbranch (a, x1__d[0]) x1__flow__d__0;\n\
             analog V(x1__flow__d__0) <+ 0;\nbranch (b, x1__d[1]) x1__flow__d__1;\n\
             analog V(x1__flow__d__1) <+ 0;"
        );

        // a port that is left open: no flow enters at its bits
        let stmts = "ip = I(pd[1]); for (i = 0; i < 2; i = i + 1) ip = ip + I(pd[i]);";
        let source = with_branch("[0:1]", "branch (<d>) pd;", stmts);
        let out = flattened(&(source + &top("leaf x1(.o(c));", "")));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("x1__ip = (0.0);"), "{out}");
        let reads = "x1__ip = x1__ip + ((x1__i) == 0 ? 0.0 : ((x1__i) == 1 ? 0.0 : 0.0));";
        assert!(top_text.contains(reads), "{out}");
        assert!(!top_text.contains("flow__") && !top_text.contains("pd"), "{out}");
        assert_eq!(tail(&out, 1), "electrical [0:1] x1__d;");

        // A branch that is declared and not read: no bit is behind a branch, and the port is
        // the nets that it is connected to, as that of a module without the declaration is.
        let stmts = "I(d[0], d[1]) <+ 2 * V(d[0], d[1]);";
        let source = with_branch("[0:1]", "branch (<d>) pd, pe[5:4];", stmts);
        let out = flattened(&(source + &top("leaf x1({a, b}, c);", "")));
        let top_text = module_of(&out, "top");
        assert!(top_text.contains("I(a, b) <+ 2 * V(a, b);"), "{out}");
        for gone in ["x1__d", "flow__", "pd", "pe", "branch"] {
            assert!(!top_text.contains(gone), "{gone}: {out}");
        }

        // two instances and an array of instances: each has its own
        let source = with_branch("[0:1]", "branch (<d>) pd;", "ip = I(pd[1]);");
        let insts = "leaf x1(w, c); leaf y[0:1]({a, b}, c);";
        let out = flattened(&(source.clone() + &top(insts, "")));
        for branch in [
            "branch (w[1], x1__d[1]) x1__flow__d__1;",
            "branch (b, y_0__d[1]) y_0__flow__d__1;",
            "branch (b, y_1__d[1]) y_1__flow__d__1;",
        ] {
            assert_eq!(out.matches(branch).count(), 1, "{branch}: {out}");
        }
        // a path to an element that the module of the instance reads
        let out = flattened(&(source + &top("leaf x1({a, b}, c);", "x = I(x1.pd[1]);")));
        assert!(module_of(&out, "top").contains("x = I(x1__flow__d__1);"), "{out}");

        // A bus port that the module declares ground stays refused for the flow into it,
        // and that is the one error.
        let source =
            with_branch("[0:1]", "branch (<d>) pd;\n    ground [0:1] d;", "ip = I(pd[1]);");
        let error = refused(source + &top("leaf x1(w, c);", ""));
        let said = "module 'leaf' has the flow into 'd' (<d>), which that module declares \
                    ground, and module 'top' has an instance of it: such a flow is not supported \
                    in an instance";
        assert!(error.starts_with(said), "{error}");
        assert_eq!(error.matches("error: ").count(), 0, "{error}");
    }

    // Concatenations of 1 to 257 nets in pieces of every kind: the leftmost net is the
    // leftmost bit of the port, whatever the width.
    #[test]
    fn concatenations_of_many_nets() {
        for width in [1usize, 2, 7, 33, 64, 257] {
            // the bits of `a` in pieces of 1, 3, 2 and 5, the last piece first
            let mut chunks: Vec<Vec<usize>> = Vec::new();
            let mut next = 0;
            while next < width {
                let size = [1, 3, 2, 5][chunks.len() % 4].min(width - next);
                chunks.push((next..next + size).collect());
                next += size;
            }
            let mut pieces = Vec::new();
            let mut nets: Vec<usize> = Vec::new();
            for (pos, chunk) in chunks.iter().enumerate().rev() {
                let (first, last) = (chunk[0], chunk[chunk.len() - 1]);
                let bits = |bits: &[usize]| {
                    bits.iter().map(|bit| format!("a[{bit}]")).collect::<Vec<_>>().join(", ")
                };
                match pos % 4 {
                    0 => {
                        pieces.push(format!("a[{first}:{last}]"));
                        nets.extend(chunk);
                    }
                    1 => {
                        pieces.push(format!("a[{last}:{first}]"));
                        nets.extend(chunk.iter().rev());
                    }
                    2 => {
                        pieces.push(format!("{{{}}}", bits(chunk)));
                        nets.extend(chunk);
                    }
                    _ => {
                        pieces.push(format!(
                            "{{a[{last}], {{{}}}}}",
                            bits(&chunk[..chunk.len() - 1])
                        ));
                        nets.push(last);
                        nets.extend(&chunk[..chunk.len() - 1]);
                    }
                }
            }
            // a concatenation without a net is none: `{a[0], {}}`
            let conn = pieces.join(", ").replace(", {}}", "}");
            let contributions: String = (0..width)
                .map(|bit| format!("        I(p[{bit}]) <+ {} * V(p[{bit}]);\n", bit + 1))
                .collect();
            let source = format!(
                r#"
`include "disciplines.vams"
module child(p);
    inout [{msb}:0] p;
    electrical [{msb}:0] p;
    analog begin
{contributions}    end
endmodule
module top(a);
    inout [0:{msb}] a;
    electrical [0:{msb}] a;
    child c({{{conn}}});
endmodule
"#,
                msb = width - 1
            );
            let out = flattened(&source);
            assert_eq!(nets.len(), width);
            for (pos, net) in nets.iter().enumerate() {
                // the leftmost net is p[width - 1]
                let factor = width - pos;
                let expected = format!("I(a[{net}]) <+ {factor} * V(a[{net}]);");
                assert!(out.contains(&expected), "width {width}, {expected}: {conn}");
            }
        }
    }

    // An array of instances takes one bit of a bus of its width for each instance. A
    // concatenation is not split over the instances.
    #[test]
    fn concatenation_and_an_array_of_instances() {
        let source = quad("{c, d, a[0], a[1]}, g", "0:3", "inout").replace(
            "quad child({c, d, a[0], a[1]}, g);",
            "quad child[0:1]({c, d, a[0], a[1]}, {c, d});",
        );
        let error = match CompilationDB::new_virtual(&source) {
            Ok(_) => panic!("accepted a concatenation for the instances of an array"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.contains(
                "'{c, d}' has 2 nets and cannot connect to scalar port 's' (a concatenation is \
                 not split over the instances of an array)"
            ),
            "{error}"
        );
        // a bus port of each instance is connected to the concatenation as a whole
        let source = source.replace("{c, d});", "g);");
        let out = flattened(&source);
        assert!(out.contains("I(a[1], g) <+ 4 * V(a[1], g);"), "{out}");
        assert_eq!(out.matches("I(c, g) <+ 1 * V(c, g);").count(), 2, "{out}");
    }

    /// A module that selects the bits of its bus port with a genvar and with a constant
    /// expression, and a parent with the instance `x1` of it
    fn line_in(parent: &str) -> String {
        format!(
            r#"
`include "disciplines.vams"
module line(a, n);
    inout a;
    inout [0:2] n;
    electrical a;
    electrical [0:2] n;
    genvar i;
    analog begin
        for (i = 0; i < 3; i = i + 1)
            I(a, n[i]) <+ (i + 1) * V(a, n[i]);
        I(n[3-1]) <+ V(n[3-1]);
    end
endmodule
module top(p, q, n);
    inout p;
    inout [0:5] q;
    inout [0:2] n;
    electrical p;
    electrical [0:5] q;
    electrical [0:2] n;
    electrical [-2:0] m;
    {parent}
    analog I(n[0], n[1]) <+ V(n[0], n[1]);
endmodule
"#
        )
    }

    #[test]
    fn computed_index_selects_the_bit_that_the_port_is_connected_to() {
        // `top` has a bus `n` of its own: it is not the port `n` of the instance
        for (actual, bit, last) in [
            ("q[0:2]", "q[x1__i]", "q[3-1]"),
            ("q[3:5]", "q[(x1__i) + 3]", "q[(3-1) + 3]"),
            ("q[5:3]", "q[5 - (x1__i)]", "q[5 - (3-1)]"),
            ("m", "m[(x1__i) - 2]", "m[(3-1) - 2]"),
            ("n", "n[x1__i]", "n[3-1]"),
            // one net for all bits
            ("{p, p, p}", "p", "p"),
        ] {
            let out = flattened(&line_in(&format!("line x1(p, {actual});")));
            let top = &out[out.find("module top").unwrap()..];
            let pass = format!("I(p, {bit}) <+ (x1__i + 1) * V(p, {bit});");
            assert!(top.contains(&pass), "{actual}: {top}");
            assert!(top.contains(&format!("I({last}) <+ V({last});")), "{actual}: {top}");
        }
    }

    #[test]
    fn index_with_a_condition_or_a_comment() {
        // `?:` in an index is no part-select, and a comment beside a literal leaves it one
        let source = line_in("line x1(p, q[3:5]);").replace(
            "I(n[3-1]) <+ V(n[3-1]);",
            "I(n[3 > 2 ? 1 : 0], n[2 // last\n ]) <+ V(n[ /* first */ 0 ]);",
        );
        let out = flattened(&source);
        let top = &out[out.find("module top").unwrap()..];
        assert!(top.contains("I(q[(3 > 2 ? 1 : 0) + 3], q[5]) <+ V(q[3]);"), "{top}");
    }

    #[test]
    fn negative_index_follows_the_port_binding_through_instances() {
        let source = r#"
`include "disciplines.vams"
module pair(p);
    inout [-1:1] p;
    electrical [-1:1] p;
    genvar i;
    analog begin
        I(p[-1]) <+ V(p[-1]);
        for (i = -1; i < 1; i = i + 1)
            I(p[i], p[i+1]) <+ 2 * V(p[i], p[i+1]);
    end
endmodule
module wrapper(b);
    inout [-3:3] b;
    electrical [-3:3] b;
    pair inner(b[-2:0]);
endmodule
module top(a);
    inout [0:6] a;
    electrical [0:6] a;
    wrapper child(a[6:0]);
endmodule
"#;
        let out = flattened(source);
        // bit k of `p` is b[k - 1], and b[j] is a[3 - j]
        let wrapper = &out[out.find("module wrapper").unwrap()..out.find("module top").unwrap()];
        assert!(wrapper.contains("I(b[-2]) <+ V(b[-2]);"), "{wrapper}");
        let (lo, hi) = ("b[(inner__i) - 1]", "b[(inner__i+1) - 1]");
        assert!(wrapper.contains(&format!("I({lo}, {hi}) <+ 2 * V({lo}, {hi});")), "{wrapper}");
        let top = &out[out.find("module top").unwrap()..];
        assert!(top.contains("I(a[5]) <+ V(a[5]);"), "{top}");
        let (lo, hi) = ("a[4 - (child__inner__i)]", "a[4 - (child__inner__i+1)]");
        assert!(top.contains(&format!("I({lo}, {hi}) <+ 2 * V({lo}, {hi});")), "{top}");
    }

    #[test]
    fn computed_index_of_an_open_bus_port_is_refused() {
        let refused = |source: &str, instance: &str| {
            let error = match CompilationDB::new_virtual(source) {
                Ok(_) => panic!("accepted a computed index of an open bus port"),
                Err(error) => error.to_string(),
            };
            assert_eq!(
                error,
                format!(
                    "bus port 'n' of instance '{instance}' (module 'line') is left open, here \
                     or further up, and 'n[i]' selects a bit of it with an index that is not \
                     an integer literal: connect the port to a bus or to a net"
                )
            );
        };
        let source = line_in("line x1(.a(p));");
        refused(&source, "x1");
        // a bit that an integer literal selects has a net of its own in an open port
        let out = flattened(&source.replace("n[i]", "n[1]").replace("n[3-1]", "n[2]"));
        assert!(out.contains("I(p, x1__open__n_1_) <+ (x1__i + 1) * V(p, x1__open__n_1_);"));

        // the port is connected to a port of the instance around it, which is left open
        let source = line_in("mid m1(.p(p));")
            + r#"
module mid(p, b);
    inout p;
    inout [0:2] b;
    electrical p;
    electrical [0:2] b;
    line x1(p, b[0:2]);
endmodule
"#;
        refused(&source, "m1__x1");
    }

    /// A module `top(a, b, c)` with the instantiation `inst` of
    /// `leaf(p, n)`, and `body` in its analog block
    fn hierarchy(inst: &str, body: &str) -> String {
        format!(
            r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1m;
    analog I(p, n) <+ g * V(p, n);
endmodule
module top(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    {inst}
    analog begin
        {body}
        I(c, b) <+ 1u * V(c, b);
    end
endmodule
"#
        )
    }

    /// The diagnostics of `source`, and whether its instantiations were flattened
    fn diagnosed(db: &CompilationDB) -> (String, bool) {
        let diagnostics = db.compilation_unit().test_diagnostics(db);
        let root = db.compilation_unit().root_file();
        let path = db.vfs().read().file_path(root).to_string();
        (diagnostics, path.ends_with("__elaborated.va"))
    }

    // The flattened text is made of the syntax tree: what the parser did not understand
    // of an instantiation is not in it, and was lost without a word.
    #[test]
    fn syntax_errors_of_an_instantiation_are_reported() {
        // the instantiation, and the line of the token that the parser did not expect
        let wrong = [
            ("leaf x1(.p a, .n(b));", 11),
            // the parenthesis is missed at the next statement
            ("leaf x1(a, b", 12),
            ("leaf x1(a b);", 11),
            ("leaf #(.g 2m) x1(a, b);", 11),
            ("leaf #(2m x1(a, b);", 11),
            ("leaf x1(.p[0](a), .n(b));", 11),
            ("leaf x1(a, b) x2(a, b);", 11),
        ];
        for (inst, line) in wrong {
            let db = CompilationDB::new_virtual(&hierarchy(inst, "")).unwrap();
            let (diagnostics, flattened) = diagnosed(&db);
            assert!(!flattened, "{inst} was flattened");
            assert!(diagnostics.contains("error: unexpected token"), "{inst}: {diagnostics}");
            // the place is one of the file as it was written
            assert!(
                diagnostics.contains(&format!("--> /root.va:{line}:")),
                "{inst}: {diagnostics}"
            );
        }
        let db = CompilationDB::new_virtual(&hierarchy("leaf x1(a, b);", "")).unwrap();
        assert_eq!(diagnosed(&db), (String::new(), true));
    }

    // What is wrong with a file that has an instantiation is reported for the file as it
    // was written: once, and at its place.
    #[test]
    fn errors_are_reported_against_the_source() {
        // a name that is not declared, in the module that has the instantiation
        let db =
            CompilationDB::new_virtual(&hierarchy("leaf x1(a, b);", "I(a, b) <+ nosuch;")).unwrap();
        let (diagnostics, flattened) = diagnosed(&db);
        assert!(!flattened);
        assert_eq!(diagnostics.matches("error: ").count(), 1, "{diagnostics}");
        assert!(diagnostics.contains("'nosuch' was not found in the current scope"));
        assert!(diagnostics.contains("--> /root.va:13:20"), "{diagnostics}");

        // and in the module that is instantiated: once, not once more for each instance
        let source = hierarchy("leaf x1(a, b); leaf x2(a, c);", "").replace("g * V(p, n)", "gg");
        let db = CompilationDB::new_virtual(&source).unwrap();
        let (diagnostics, flattened) = diagnosed(&db);
        assert!(!flattened);
        assert_eq!(diagnostics.matches("error: ").count(), 1, "{diagnostics}");
        assert!(diagnostics.contains("--> /root.va:6:23"), "{diagnostics}");

        // a syntax error anywhere in the file
        let db =
            CompilationDB::new_virtual(&hierarchy("leaf x1(a, b);", "I(a, b) <+ 1u * * V(a, b);"))
                .unwrap();
        let (diagnostics, flattened) = diagnosed(&db);
        assert!(!flattened);
        assert!(diagnostics.contains("--> /root.va:13:25"), "{diagnostics}");
    }

    // A warning of a file with an instantiation is one of the file as it was written too:
    // once, at its place, and not one of the flattened text.
    #[test]
    fn warnings_are_reported_against_the_source() {
        // in the module that has the instantiation
        let source = hierarchy(
            "leaf x1(a, b);\n    real held;",
            "@(cross(V(a, b) - 0.5, +1)) held = V(a, b);\n        I(a, b) <+ 1u * held;",
        );
        let db = CompilationDB::new_virtual(&source).unwrap();
        let (diagnostics, flattened) = diagnosed(&db);
        assert!(flattened);
        assert_eq!(diagnostics.matches("warning[").count(), 1, "{diagnostics}");
        assert!(diagnostics.contains("--> /root.va:14:"), "{diagnostics}");
        assert!(!diagnostics.contains("__elaborated"), "{diagnostics}");
        assert_eq!(db.compilation_unit().name(&db), "root.va");

        // in the module that is instantiated: once, not once more for each instance
        let source = hierarchy("leaf x1(a, b), x2(a, c);", "").replace(
            "analog I(p, n) <+ g * V(p, n);",
            "real h;\n    analog begin\n        @(cross(V(p, n), +1)) h = V(p, n);\n        \
             I(p, n) <+ g * h;\n    end",
        );
        let db = CompilationDB::new_virtual(&source).unwrap();
        let (diagnostics, flattened) = diagnosed(&db);
        assert!(flattened);
        assert_eq!(diagnostics.matches("warning[").count(), 1, "{diagnostics}");
        assert!(diagnostics.contains("--> /root.va:8:"), "{diagnostics}");
        assert!(!diagnostics.contains("__elaborated"), "{diagnostics}");
    }

    // What is an error depends on the options (-s): the file is looked at again when they
    // change. $random is an error in a compact model and none with -s.
    #[test]
    fn the_options_decide_again() {
        let source = hierarchy("leaf x1(a, b);", "I(a, b) <+ 1u * $random;");
        let mut db = CompilationDB::new_virtual(&source).unwrap();
        let (diagnostics, flattened) = diagnosed(&db);
        assert!(!flattened);
        assert_eq!(diagnostics.matches("error: ").count(), 1, "{diagnostics}");
        assert!(diagnostics.contains("--> /root.va:13:"), "{diagnostics}");

        db.set_full_semantics_flag(true).unwrap();
        assert_eq!(diagnosed(&db), (String::new(), true));
        let text = db.parse(db.compilation_unit().root_file()).tree().syntax().text().to_string();
        assert!(text.contains("x1__g"), "{text}");

        // and back: the file as it was written, with its error
        db.set_full_semantics_flag(false).unwrap();
        let (diagnostics, flattened) = diagnosed(&db);
        assert!(!flattened);
        assert_eq!(diagnostics.matches("error: ").count(), 1, "{diagnostics}");

        // a file without an error is flattened with both
        let mut db = CompilationDB::new_virtual(&hierarchy("leaf x1(a, b);", "")).unwrap();
        assert!(diagnosed(&db).1);
        db.set_full_semantics_flag(true).unwrap();
        assert_eq!(diagnosed(&db), (String::new(), true));
    }

    // The connections of the ports of an instance: one too many, a name that is no port,
    // by order and by name in one list, a port twice. Each was dropped without a word.
    #[test]
    fn port_connection_errors_are_reported() {
        let wrong = [
            ("leaf x1(a, b, c);", "has 3 port connection(s), but 'leaf' only declares 2 port(s)"),
            ("leaf x1(.p(a), .q(b));", "module 'leaf' has no port named 'q' (instance 'x1')"),
            ("leaf x1(a, .n(b));", "connects its ports by order and by name"),
            ("leaf x1(.p(a), b);", "connects its ports by order and by name"),
            ("leaf x1(.p(a), .p(c), .n(b));", "port 'p' of module 'leaf' is connected more than"),
        ];
        for (inst, message) in wrong {
            let db = CompilationDB::new_virtual(&hierarchy(inst, "")).unwrap();
            let (diagnostics, flattened) = diagnosed(&db);
            assert!(!flattened, "{inst} was flattened");
            assert_eq!(diagnostics.matches("error: ").count(), 1, "{inst}: {diagnostics}");
            assert!(diagnostics.contains(message), "{inst}: {diagnostics}");
            assert!(diagnostics.contains("--> /root.va:11:5"), "{inst}: {diagnostics}");
        }
        // "When a module is instantiated, all of its ports need not be connected." (6.5.6)
        let right = [
            "leaf x1(a, b);",
            "leaf x1(.n(b), .p(a));",
            "leaf x1(a);",
            "leaf x1(a, );",
            "leaf x1(.p(a), .n());",
            "leaf x1(.n(b));",
            "leaf x1();",
        ];
        for inst in right {
            let db = CompilationDB::new_virtual(&hierarchy(inst, "")).unwrap();
            assert_eq!(diagnosed(&db), (String::new(), true), "{inst}");
        }
    }

    // "The return value shall be one (1) if the parameter was overridden, either by a
    // defparam statement or by a module instance parameter value assignment, and zero (0)
    // otherwise." "The return value shall be one (1) if the port was connected to a net (by
    // order or by name) when the module was instantiated, and zero (0) otherwise."
    // (Verilog-AMS 2023, 9.19) In the flattened text the parameter of an instance is a
    // parameter with the value of the instantiation for its default value, and the port is
    // the net that it is connected to: `$param_given(x1__g)` asked whether the simulator
    // had set that parameter, and `$port_connected(x1__open__s)` was no port.
    #[test]
    fn the_hierarchy_detection_functions_of_an_instance() {
        let source = |inst: &str| {
            format!(
                r#"`include "disciplines.vams"
module unit(p, n, s);
    inout p, n, s;
    electrical p, n, s;
    parameter real g = 1u;
    parameter real h = 2u;
    parameter real seen = $param_given(g) ? 8m : 0.0;
    analog begin
        I(p, n) <+ (($param_given(g) ? 1m : 0.0) + ($param_given ( /* of */ h ) ? 2m : 0.0)
            + ($port_connected(s) ? 4m : 0.0) + seen + g) * V(p, n);
    end
endmodule
module busd(p, n, d);
    inout p, n;
    inout [1:0] d;
    electrical p, n;
    electrical [1:0] d;
    analog I(p, n) <+ ($port_connected(d[0]) ? 1m : 0.0) * V(p, n) + 5u * V(d[1], n);
endmodule
module mid(p, n, t);
    inout p, n, t;
    electrical p, n, t;
    parameter real q = 4u;
    analog I(p, n) <+ (($param_given(q) ? 32m : 0.0) + ($port_connected(t) ? 64m : 0.0)) * V(p, n);
    unit #(.g($param_given(q) ? q : 9u)) u(p, n, t);
endmodule
module top(a, b, c);
    inout a, b, c;
    electrical a, b, c, inner;
    electrical [1:0] w;
    parameter real k = 3u;
    analog I(a, b) <+ (($param_given(k) ? 128m : 0.0) + ($port_connected(c) ? 256m : 0.0)) * V(a, b);
    {inst}
endmodule
"#
            )
        };
        // the calls of the two functions in `top`, in the order of the text
        let calls = |out: &str| -> Vec<String> {
            let top = module_of(out, "top");
            let mut calls = Vec::new();
            for function in ["$param_given", "$port_connected"] {
                for (at, _) in top.match_indices(function) {
                    let end = at + top[at..].find(')').unwrap() + 1;
                    calls.push((at, top[at..end].to_owned()));
                }
            }
            calls.sort();
            calls.into_iter().map(|(_, call)| call).collect()
        };
        // the functions of `top` itself are what they were, in every case
        let own = ["$param_given(k)", "$port_connected(c)"];
        // nothing is assigned: the parameters of the instance are asked for
        let asked =
            ["$param_given(x1__g)", "$param_given(x1__g)", "$param_given ( /* of */ x1__h )"];
        let cases: [(&str, &[&str], &[&str]); 9] = [
            // the port is connected
            ("unit x1(a, b, c);", &asked, &["(1 ? 4m : 0.0)"]),
            // assigned by name: the function of that parameter is 1, in the default value
            // of another parameter as well
            (
                "unit #(.g(2u)) x1(a, b, c);",
                &["$param_given ( /* of */ x1__h )"],
                &["x1__seen = 1 ? 8m : 0.0;", "((1 ? 1m : 0.0)", "(1 ? 4m : 0.0)"],
            ),
            // by order, and the port left open
            (
                "unit #(3u, 4u) x1(a, b);",
                &[],
                &["x1__seen = 1 ? 8m : 0.0;", "((1 ? 1m : 0.0) + (1 ? 2m : 0.0)", "(0 ? 4m : 0.0)"],
            ),
            ("unit x1(.p(a), .n(b), .s());", &asked, &["(0 ? 4m : 0.0)"]),
            ("unit x1(a, b, );", &asked, &["(0 ? 4m : 0.0)"]),
            // a net of the module, and a parameter of it
            (
                "unit #(.h(k)) x1(a, b, inner);",
                &["$param_given(x1__g)", "$param_given(x1__g)"],
                &["(1 ? 2m : 0.0)", "(1 ? 4m : 0.0)", "x1__h = k;"],
            ),
            // a bit of a bus port
            ("busd x1(a, b, w);", &[], &["(1 ? 1m : 0.0)"]),
            ("busd x1(a, b);", &[], &["(0 ? 1m : 0.0)"]),
            // through two levels: the functions of `mid` are those of its instance, also
            // in the value that it assigns to a parameter of its own instance
            (
                "mid #(.q(7u)) x1(a, b);",
                &["$param_given ( /* of */ x1__u__h )"],
                &[
                    "((1 ? 32m : 0.0) + (0 ? 64m : 0.0))",
                    "x1__u__g = 1 ? x1__q : 9u;",
                    "x1__u__seen = 1 ? 8m : 0.0;",
                    "(1 ? 4m : 0.0)",
                ],
            ),
        ];
        for (inst, kept, has) in cases {
            let out = flattened(&source(inst));
            let mut expected: Vec<&str> = own.to_vec();
            expected.extend(kept.iter());
            let mut found = calls(&out);
            found.sort();
            expected.sort_unstable();
            let top = module_of(&out, "top");
            assert_eq!(found, expected, "{inst}: {top}");
            for text in has {
                assert!(top.contains(text), "{inst}: no {text} in {top}");
            }
        }
        // a module that is compiled by itself keeps its functions
        let out = flattened(&source("unit #(.g(2u)) x1(a, b, c);"));
        let unit = module_of(&out, "unit");
        assert!(unit.contains("seen = $param_given(g) ? 8m : 0.0;"), "{out}");
        assert!(unit.contains("($port_connected(s) ? 4m : 0.0)"), "{out}");
    }

    // The parameter assignments of an instantiation are all by order or all by name
    // (Syntax 6-2); "Once a parameter is assigned a value, there shall not be another
    // assignment to this parameter name." (6.3.3); "it shall be an error to specify an
    // override for a parameter by its original name and one or more aliases, or by more
    // than one alias" (3.4.7). Before, `#(4u, .h(5u))` dropped the `4u` and
    // `#(.g(4u), .g(5u))` took the `5u`, both without a word, and an alias was "no
    // parameter" of the module.
    #[test]
    fn parameter_assignment_errors_are_reported() {
        let source = |inst: &str| {
            format!(
                r#"`include "disciplines.vams"
module res(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1u;
    parameter real h = 2u;
    localparam real twice = 2 * g;
    aliasparam conductance = g;
    aliasparam gg = g;
    aliasparam m = $mfactor;
    analog I(p, n) <+ (g + 3 * h + ($param_given(g) ? 1m : 0.0)) * V(p, n);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    {inst}
endmodule
"#
            )
        };
        let wrong = [
            ("res #(4u, .h(5u)) x1(a, b);", "assigns its parameters by order and by name"),
            ("res #(.g(4u), 5u) x1(a, b);", "assigns its parameters by order and by name"),
            (
                "res #(.g(4u), .g(5u)) x1(a, b);",
                "parameter 'g' of module 'res' is assigned more than once (instance 'x1')",
            ),
            (
                "res #(.g(), .h(1u), .g(5u)) x1(a, b);",
                "parameter 'g' of module 'res' is assigned more than once (instance 'x1')",
            ),
            (
                "res #(.g(4u), .conductance(5u)) x1(a, b);",
                "parameter 'g' of module 'res' is assigned more than once (instance 'x1'): as \
                 'g' and by its alias 'conductance'",
            ),
            (
                "res #(.conductance(4u), .gg(5u)) x1(a, b);",
                "parameter 'g' of module 'res' is assigned more than once (instance 'x1'): by \
                 its aliases 'conductance' and 'gg'",
            ),
            (
                "res #(.conductance(4u), .conductance(5u)) x1(a, b);",
                "parameter 'g' of module 'res' is assigned more than once (instance 'x1')",
            ),
            (
                "res #(.m(3)) x1(a, b);",
                "the hierarchical system parameter '$mfactor' of an instance cannot be set \
                 (instance 'x1', by its alias 'm')",
            ),
            (
                "res #(.$mfactor(3)) x1(a, b);",
                "the hierarchical system parameter '$mfactor' of an instance cannot be set \
                 (instance 'x1')",
            ),
            (
                "res #(.g(4u), .$xposition(1u)) x1(a, b);",
                "the hierarchical system parameter '$xposition' of an instance cannot be set \
                 (instance 'x1')",
            ),
            ("res #(.twice(3u)) x1(a, b);", "'twice' is a local parameter"),
            ("res #(.nosuch(3u)) x1(a, b);", "module 'res' has no parameter named 'nosuch'"),
            ("res #(1u, 2u, 3u) x1(a, b);", "but 'res' only declares 2"),
        ];
        for (inst, message) in wrong {
            let db = CompilationDB::new_virtual(&source(inst)).unwrap();
            let (diagnostics, flattened) = diagnosed(&db);
            assert!(!flattened, "{inst} was flattened");
            assert_eq!(diagnostics.matches("error: ").count(), 1, "{inst}: {diagnostics}");
            assert!(diagnostics.contains(message), "{inst}: {diagnostics}");
            assert!(diagnostics.contains("--> /root.va:16:5"), "{inst}: {diagnostics}");
        }
        // an alias, a name without a value, and an empty list: the default value of the
        // parameter of the instance, and whether the instantiation assigns `g`
        let right = [
            ("res #() x1(a, b);", "x1__g = 1u;", false),
            ("res #(4u, 5u) x1(a, b);", "x1__g = 4u;", true),
            ("res #(.conductance(4u)) x1(a, b);", "x1__g = 4u;", true),
            ("res #(.gg(5u), .h(1u)) x1(a, b);", "x1__g = 5u;", true),
            ("res #(.g()) x1(a, b);", "x1__g = 1u;", false),
            ("res #(.g(), .h(4u)) x1(a, b);", "x1__h = 4u;", false),
            ("res #(.conductance()) x1(a, b);", "x1__g = 1u;", false),
        ];
        for (inst, default, assigned) in right {
            let db = CompilationDB::new_virtual(&source(inst)).unwrap();
            assert_eq!(diagnosed(&db), (String::new(), true), "{inst}");
            let out = flattened(&source(inst));
            assert!(module_of(&out, "top").contains(default), "{inst}: {out}");
            let given =
                if assigned { "(1 ? 1m : 0.0)" } else { "($param_given(x1__g) ? 1m : 0.0)" };
            assert!(module_of(&out, "top").contains(given), "{inst}: {out}");
        }
    }

    /// Modules with an array parameter, `top(a, b)` with the items `items`, and behind it a
    /// module with an array variable and a variable `\w[1] `, and one with a parameter `\q[0] `
    fn array_params(items: &str) -> String {
        format!(
            r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    (* type = "instance" *) parameter real arr[0:1] = '{{1.0, 2.0}} from [0:inf);
    aliasparam coef = arr;
    localparam integer loc[1:0] = '{{4, 2}};
    parameter real pp = arr[1];
    analog I(p, n) <+ (($param_given(arr) ? 50.0 : 70.0) + arr[0] + loc[1] * pp) * V(p, n);
endmodule
module mid(p, n);
    inout p, n;
    electrical p, n;
    parameter real q[0:1] = '{{5.0, 6.0}};
    leaf #(.coef('{{q[1], 2.0 * q[0]}})) y(p, n);
endmodule
module three(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    parameter real arr[0:2] = '{{1.0, 2.0, 3.0}};
    parameter real h = 1.0;
    analog I(p, n) <+ (g + h + arr[0] + arr[1] + arr[2]) * V(p, n);
endmodule
module two(p, n);
    inout p, n;
    electrical p, n;
    parameter real c[0:1][0:2] = '{{'{{1.0, 2.0, 3.0}}, '{{4.0, 5.0, 6.0}}}};
    analog I(p, n) <+ (c[0][1] + c[1][0]) * V(p, n);
endmodule
module scal(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    analog I(p, n) <+ g * V(p, n);
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    parameter real k = 2.0;
    parameter integer n = 2;
    parameter real arr[0:1] = '{{7.0, 8.0}};
    {items}
endmodule
module vars(p, n);
    inout p, n;
    electrical p, n;
    real v[0:1];
    real \w[1] ;
    analog begin
        v[0] = V(p, n);
        v[1] = 2.0 * v[0];
        \w[1]  = 3.0 * v[1];
        I(p, n) <+ v[0] + \w[1] ;
    end
endmodule
module esc(p, n);
    inout p, n;
    electrical p, n;
    parameter real \q[0]  = 3.0;
    analog I(p, n) <+ \q[0]  * V(p, n);
endmodule
"#
        )
    }

    // "It requires these arrays be initialized in their definitions and allows overriding
    // their values, as with other parameter types." (Verilog-AMS 2023, 3.4.4) An array
    // parameter of an instance is an array of the module that has the instance, with the
    // name of the instance in front of its own as every other item of it has, and the
    // assignment pattern of the instantiation is its default value. Before, it kept its
    // name (`parameter real arr[0:1]` for each of two instances: "'arr' was already
    // declared in this scope"), by name it was "no parameter" of its module, and by order
    // each element took a place: the pattern was dropped without a word.
    #[test]
    fn an_array_parameter_of_an_instance() {
        let out = flattened(&array_params(
            "leaf x1(a, b);
    leaf #('{k, arr[1]}) x2(a, b);
    mid #(.q('{3.0, 4.0})) x3(a, b);
    analog I(a, b) <+ (arr[0] + x1.arr[1] + x3.y.arr[0]) * V(a, b);",
        ));
        let top = module_of(&out, "top");
        for text in [
            r#"(* type = "instance" *) parameter real x1__arr[0:1] = '{1.0, 2.0} from [0:inf);"#,
            "aliasparam x1__coef = x1__arr;",
            "localparam integer x1__loc[1:0] = '{4, 2};",
            "parameter real x1__pp = x1__arr[1];",
            "analog I(a, b) <+ (($param_given(x1__arr) ? 50.0 : 70.0) + x1__arr[0] + x1__loc[1] * \
             x1__pp) * V(a, b);",
            // by order: the array takes one place, and the function knows that it is given
            r#"(* type = "instance" *) parameter real x2__arr[0:1] = '{k, arr[1]} from [0:inf);"#,
            "analog I(a, b) <+ ((1 ? 50.0 : 70.0) + x2__arr[0] + x2__loc[1] * x2__pp) * V(a, b);",
            // through two levels, by the alias: the elements read the array of `mid`
            "parameter real x3__q[0:1] = '{3.0, 4.0};",
            "(* type = \"instance\" *) parameter real x3__y__arr[0:1] = '{x3__q[1], 2.0 * x3__q[0]} \
             from [0:inf);",
            "analog I(a, b) <+ ((1 ? 50.0 : 70.0) + x3__y__arr[0] + x3__y__loc[1] * x3__y__pp) * \
             V(a, b);",
            // the array of `top` itself, and the elements by a path
            "parameter real arr[0:1] = '{7.0, 8.0};",
            "analog I(a, b) <+ (arr[0] + x1__arr[1] + x3__y__arr[0]) * V(a, b);",
        ] {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }
        // no array of an instance under its bare name
        assert!(!top.contains("real arr[0:1] = '{1.0, 2.0}"), "{top}");
        assert_eq!(top.matches(" arr[0:1] = ").count(), 1, "{top}");
    }

    // "An array assigned to an instance of a module to override the default value of an
    // array parameter shall be of the exact size of the parameter array, as determined by
    // its declaration." (Verilog-AMS 2023, 3.4.4) An assignment pattern is the value of an
    // array ("Parameter array assignment in an instantiation", 4.2.14) and of nothing else,
    // and by order an array takes one place. Each is said once, at the instantiation. So is
    // a pattern in parentheses, however many there are: for a parameter that is no array it
    // was a type mismatch at a line of the flattened text; for an array it is no pattern.
    #[test]
    fn array_parameter_assignment_errors_are_reported() {
        let size = "the array parameter 'arr' of module 'leaf' has 2 elements and is assigned";
        let no_pattern = "is assigned a value that is not an assignment pattern (instance 'x1')";
        let wrong = [
            ("leaf #(.arr('{1.0})) x1(a, b);", format!("{size} 1 value (instance 'x1')")),
            ("leaf #('{1.0, 2.0, 3.0}) x1(a, b);", format!("{size} 3 values (instance 'x1')")),
            ("leaf #(.coef('{3{1.0}})) x1(a, b);", format!("{size} 3 values (instance 'x1')")),
            (
                "two #(.c('{'{1.0, 2.0, 3.0}})) x1(a, b);",
                "the array parameter 'c' of module 'two' has 2 elements in its first range and is \
                 assigned 1 value there (instance 'x1')"
                    .to_owned(),
            ),
            (
                "two #(.c('{'{1.0, 2.0, 3.0}, '{4.0, 5.0}})) x1(a, b);",
                "the array parameter 'c' of module 'two' has 3 elements in its second range and is \
                 assigned 2 values there (instance 'x1')"
                    .to_owned(),
            ),
            (
                "two #(.c('{1.0, 2.0})) x1(a, b);",
                "a value for an element of the first range of the array parameter 'c' of module \
                 'two' is not an assignment pattern (instance 'x1')"
                    .to_owned(),
            ),
            (
                "leaf #(.arr('{n{3.0}})) x1(a, b);",
                "the replication count of the pattern that is assigned to the array parameter \
                 'arr' of module 'leaf' is not a positive integer constant (instance 'x1')"
                    .to_owned(),
            ),
            // a value that is no pattern: a number, an array of the module, an element of it
            (
                "leaf #(.arr(3.0)) x1(a, b);",
                format!("the array parameter 'arr' of module 'leaf' {no_pattern}"),
            ),
            (
                "leaf #(.arr(arr)) x1(a, b);",
                format!("the array parameter 'arr' of module 'leaf' {no_pattern}"),
            ),
            (
                "leaf #(arr[0]) x1(a, b);",
                format!("the array parameter 'arr' of module 'leaf' {no_pattern}"),
            ),
            (
                "two #(.c(3.0)) x1(a, b);",
                format!("the array parameter 'c' of module 'two' {no_pattern}"),
            ),
            // by order an array takes one place
            (
                "three #(5.0, 6.0) x1(a, b);",
                format!("the array parameter 'arr' of module 'three' {no_pattern}"),
            ),
            (
                "three #(5.0, 6.0, 7.0, 8.0) x1(a, b);",
                "instance 'x1' of module 'three' has 4 positional parameter override(s), but \
                 'three' only declares 3"
                    .to_owned(),
            ),
            (
                "leaf #(1.0, 2.0) x1(a, b);",
                format!("the array parameter 'arr' of module 'leaf' {no_pattern}"),
            ),
            (
                "leaf #(1.0, 2.0, 3.0) x1(a, b);",
                "instance 'x1' of module 'leaf' has 3 positional parameter override(s), but 'leaf' \
                 only declares 2"
                    .to_owned(),
            ),
            // a pattern for a parameter that is no array
            (
                "scal #(.g('{1.0, 2.0})) x1(a, b);",
                "parameter 'g' of module 'scal' is not an array and is assigned an assignment \
                 pattern (instance 'x1')"
                    .to_owned(),
            ),
            (
                "three #('{5.0}) x1(a, b);",
                "parameter 'g' of module 'three' is not an array and is assigned an assignment \
                 pattern (instance 'x1')"
                    .to_owned(),
            ),
            // a pattern in parentheses: one pair and three, by name and by order
            (
                "scal #(.g(('{1.0, 2.0}))) x1(a, b);",
                "parameter 'g' of module 'scal' is not an array and is assigned an assignment \
                 pattern (instance 'x1')"
                    .to_owned(),
            ),
            (
                "scal #(.g(((('{1.0, 2.0}))))) x1(a, b);",
                "parameter 'g' of module 'scal' is not an array and is assigned an assignment \
                 pattern (instance 'x1')"
                    .to_owned(),
            ),
            (
                "three #(((('{5.0})))) x1(a, b);",
                "parameter 'g' of module 'three' is not an array and is assigned an assignment \
                 pattern (instance 'x1')"
                    .to_owned(),
            ),
            (
                "leaf #(.arr(('{3.0, 4.0}))) x1(a, b);",
                format!("the array parameter 'arr' of module 'leaf' {no_pattern}"),
            ),
            (
                "leaf #(((('{3.0, 4.0})))) x1(a, b);",
                format!("the array parameter 'arr' of module 'leaf' {no_pattern}"),
            ),
            // a local array
            (
                "leaf #(.loc('{1, 2})) x1(a, b);",
                "'loc' is a local parameter of module 'leaf' and cannot be set (instance 'x1')"
                    .to_owned(),
            ),
        ];
        for (inst, message) in &wrong {
            let db = CompilationDB::new_virtual(&array_params(inst)).unwrap();
            let (diagnostics, was_flattened) = diagnosed(&db);
            assert!(!was_flattened, "{inst} was flattened");
            assert_eq!(diagnostics.matches("error: ").count(), 1, "{inst}: {diagnostics}");
            assert!(diagnostics.contains(&format!("error: {message}\n")), "{inst}: {diagnostics}");
            assert!(diagnostics.contains("--> /root.va:43:5"), "{inst}: {diagnostics}");
        }
        // two instances of one statement: each is told
        let db =
            CompilationDB::new_virtual(&array_params("leaf #(.arr('{1.0})) x1(a, b), x2(a, b);"))
                .unwrap();
        let (diagnostics, was_flattened) = diagnosed(&db);
        assert!(!was_flattened);
        assert_eq!(diagnostics.matches("error: ").count(), 2, "{diagnostics}");
        for instance in ["x1", "x2"] {
            let message = format!("{size} 1 value (instance '{instance}')");
            assert_eq!(diagnostics.matches(&message).count(), 1, "{diagnostics}");
        }
        // what is right, with the default value that the array of the instance has
        let right = [
            ("leaf #(.arr('{3.0, 4.0})) x1(a, b);", "x1__arr[0:1] = '{3.0, 4.0} from"),
            ("leaf #('{3.0, 4.0}, 5.0) x1(a, b);", "x1__arr[0:1] = '{3.0, 4.0} from"),
            (
                "leaf #(.coef('{k, 2.0 * arr[1]})) x1(a, b);",
                "x1__arr[0:1] = '{k, 2.0 * arr[1]} from",
            ),
            ("leaf #(.arr('{2{3.0}})) x1(a, b);", "x1__arr[0:1] = '{2{3.0}} from"),
            ("leaf #(.arr()) x1(a, b);", "x1__arr[0:1] = '{1.0, 2.0} from"),
            // the elements of a pattern in parentheses, and a number in parentheses
            ("leaf #(.arr('{(3.0), ((4.0))})) x1(a, b);", "x1__arr[0:1] = '{(3.0), ((4.0))} from"),
            ("scal #(.g(((3.0)))) x1(a, b);", "parameter real x1__g = ((3.0));"),
            ("three #(5.0, '{7.0, 8.0, 9.0}, 6.0) x1(a, b);", "x1__arr[0:2] = '{7.0, 8.0, 9.0};"),
            (
                "two #(.c('{'{5.0, 6.0, 7.0}, '{8.0, 9.0, 10.0}})) x1(a, b);",
                "x1__c[0:1][0:2] = '{'{5.0, 6.0, 7.0}, '{8.0, 9.0, 10.0}};",
            ),
        ];
        for (inst, default) in right {
            let out = flattened(&array_params(inst));
            assert_eq!(module_of(&out, "top").matches(default).count(), 1, "{inst}: {out}");
        }
        let out = flattened(&array_params("leaf #('{3.0, 4.0}, 5.0) x1(a, b);"));
        assert!(module_of(&out, "top").contains("parameter real x1__pp = 5.0;"), "{out}");
        let out = flattened(&array_params("three #(5.0, '{7.0, 8.0, 9.0}, 6.0) x1(a, b);"));
        assert!(module_of(&out, "top").contains("parameter real x1__g = 5.0;"), "{out}");
        assert!(module_of(&out, "top").contains("parameter real x1__h = 6.0;"), "{out}");
    }

    // The array of an instance has the name of the instance in front of its own where the
    // instances are flattened, and an item of the module that has the instance can have
    // that name: it is said at the instantiation, as for a parameter that is no array, and
    // so is an array of the module with the name that an item of an instance gets. A name
    // `arr` of the module beside the array `arr` of an instance is no such thing. A port
    // that is connected to the name of an array parameter is connected to no net.
    //
    // A name that is spelled like an element of an array of an instance where the instances
    // are flattened (`\x1__arr[0] ` beside the array `arr` of `x1`) is refused at the
    // instantiation as well: an element of an array is known by the name of the array and
    // its index, so that such a name was the element (the module compiled without the
    // parameter that the name declares), or "'x1__arr[0]' was already declared in this
    // scope" at a line of the flattened text. For an array parameter, a local array and an
    // array variable of the instance, through two levels, in an array of instances, with
    // two ranges, and the other way round: a name of the instance beside an array of the
    // module. An index outside of the range is no element.
    #[test]
    fn the_name_of_an_array_parameter_of_an_instance() {
        let module_item = "where the instances are flattened: rename the instance or that item \
                           of the module";
        // the items of `top`, the line of them that is refused and the column of what is
        // marked there, and the message
        let wrong = [
            (
                "parameter real x1__arr = 3.0;\n    leaf x1(a, b);",
                ("leaf x1(a, b);", 10),
                format!(
                    "array parameter 'arr' of instance 'x1' (module 'leaf') and parameter \
                     'x1__arr' of module 'top' both have the name 'x1__arr' {module_item}"
                ),
            ),
            (
                "parameter real x1__g[0:1] = '{1.0, 2.0};\n    scal x1(a, b);",
                ("scal x1(a, b);", 10),
                format!(
                    "parameter 'g' of instance 'x1' (module 'scal') and array parameter 'x1__g' \
                     of module 'top' both have the name 'x1__g' {module_item}"
                ),
            ),
            (
                "leaf x1(a, b);\n    real x1__arr[0:1];",
                ("leaf x1(a, b);", 10),
                format!(
                    "array parameter 'arr' of instance 'x1' (module 'leaf') and array variable \
                     'x1__arr' of module 'top' both have the name 'x1__arr' {module_item}"
                ),
            ),
            (
                "leaf x_0(a, b);\n    leaf x[0:1](a, b);",
                ("leaf x[0:1](a, b);", 10),
                "array parameter 'arr' of instance 'x[0]' (module 'leaf') and array parameter \
                 'arr' of instance 'x_0' (module 'leaf') both have the name 'x_0__arr' where the \
                 instances are flattened: rename one of the two instances"
                    .to_owned(),
            ),
            (
                "scal x1(a, arr);",
                ("scal x1(a, arr);", 16),
                "'arr' is a parameter of module 'top', not a net".to_owned(),
            ),
            // a name that is spelled like an element
            (
                "parameter real \\x1__arr[0]  = 3.0;\n    leaf x1(a, b);",
                ("leaf x1(a, b);", 10),
                format!(
                    "parameter 'arr[0]' of instance 'x1' (module 'leaf') and parameter \
                     'x1__arr[0]' of module 'top' both have the name 'x1__arr[0]' {module_item}"
                ),
            ),
            (
                "leaf x1(a, b);\n    real \\x1__arr[1] ;",
                ("leaf x1(a, b);", 10),
                format!(
                    "parameter 'arr[1]' of instance 'x1' (module 'leaf') and variable \
                     'x1__arr[1]' of module 'top' both have the name 'x1__arr[1]' {module_item}"
                ),
            ),
            (
                "localparam real \\x1__loc[1]  = 3.0;\n    leaf x1(a, b);",
                ("leaf x1(a, b);", 10),
                format!(
                    "parameter 'loc[1]' of instance 'x1' (module 'leaf') and parameter \
                     'x1__loc[1]' of module 'top' both have the name 'x1__loc[1]' {module_item}"
                ),
            ),
            (
                "real \\x1__v[0] ;\n    vars x1(a, b);",
                ("vars x1(a, b);", 10),
                format!(
                    "variable 'v[0]' of instance 'x1' (module 'vars') and variable 'x1__v[0]' of \
                     module 'top' both have the name 'x1__v[0]' {module_item}"
                ),
            ),
            (
                "parameter real \\x3__y__arr[1]  = 3.0;\n    mid x3(a, b);",
                ("mid x3(a, b);", 9),
                format!(
                    "parameter 'arr[1]' of instance 'x3.y' (module 'leaf') and parameter \
                     'x3__y__arr[1]' of module 'top' both have the name 'x3__y__arr[1]' \
                     {module_item}"
                ),
            ),
            (
                "parameter real \\x_0__arr[1]  = 3.0;\n    leaf x[0:1](a, b);",
                ("leaf x[0:1](a, b);", 10),
                format!(
                    "parameter 'arr[1]' of instance 'x[0]' (module 'leaf') and parameter \
                     'x_0__arr[1]' of module 'top' both have the name 'x_0__arr[1]' {module_item}"
                ),
            ),
            (
                "parameter real \\x1__c[1][2]  = 3.0;\n    two x1(a, b);",
                ("two x1(a, b);", 9),
                format!(
                    "parameter 'c[1][2]' of instance 'x1' (module 'two') and parameter \
                     'x1__c[1][2]' of module 'top' both have the name 'x1__c[1][2]' {module_item}"
                ),
            ),
            // the other way round: the name is in the instance, the array in `top`
            (
                "parameter real x1__q[0:1] = '{1.0, 2.0};\n    esc x1(a, b);",
                ("esc x1(a, b);", 9),
                format!(
                    "parameter 'q[0]' of instance 'x1' (module 'esc') and parameter 'x1__q[0]' \
                     of module 'top' both have the name 'x1__q[0]' {module_item}"
                ),
            ),
            (
                "vars x1(a, b);\n    real x1__w[0:1];",
                ("vars x1(a, b);", 10),
                format!(
                    "variable 'w[1]' of instance 'x1' (module 'vars') and variable 'x1__w[1]' of \
                     module 'top' both have the name 'x1__w[1]' {module_item}"
                ),
            ),
        ];
        for (items, (at, column), message) in &wrong {
            let source = array_params(items);
            let error = match CompilationDB::new_virtual(&source) {
                Ok(_) => panic!("{items} was accepted"),
                Err(error) => error.to_string(),
            };
            assert!(error.starts_with(&format!("{message}\n")), "{items}: {error}");
            assert_eq!(error.matches("-->").count(), 1, "{items}: {error}");
            assert_eq!(error.matches("error: ").count(), 0, "{items}: {error}");
            let line = 1 + source.lines().position(|line| line.trim() == *at).unwrap();
            assert!(error.contains(&format!("--> /root.va:{line}:{column}\n")), "{items}: {error}");
        }

        // the names `arr` and `coef` of `top` beside those of an instance, and a name of
        // `top` that is no element of the array of the instance: its index is outside of
        // the range
        let out = flattened(&array_params(
            "real coef;\n    parameter real \\x1__arr[2]  = 3.0;\n    leaf x1(a, b);\n    analog \
             begin\n        coef = arr[0] + \\x1__arr[2]  + x1.arr[1];\n        I(a, b) <+ coef * \
             V(a, b);\n    end",
        ));
        let top = module_of(&out, "top");
        for text in [
            "parameter real arr[0:1] = '{7.0, 8.0};",
            "real coef;",
            "aliasparam x1__coef = x1__arr;",
            "parameter real x1__arr[0:1] = '{1.0, 2.0} from [0:inf);",
            "parameter real \\x1__arr[2]  = 3.0;",
        ] {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }
    }

    // A name of a named block of the module that has the instance is refused in the same
    // way: inside the block a path into the instance (`x1.g`, `x1.arr[0]`) is written with
    // the name that the item of the instance has in the module, and was the item of the
    // block (`real x1__g;`, `real \x1__arr[0] ;`). At any depth, for every kind of item
    // that a block declares, through two levels, and whether or not the block reads a path.
    // A variable of an analog function of the module is none: a path is refused there.
    #[test]
    fn the_name_of_an_item_of_a_named_block_beside_an_instance() {
        let module_item = "where the instances are flattened: rename the instance or that item \
                           of the module";
        let wrong = [
            (
                "leaf x1(a, b);\n    analog begin : tb\n        real \\x1__arr[0] ;\n        \
                 \\x1__arr[0]  = x1.arr[0];\n        I(a, b) <+ \\x1__arr[0]  * V(a, b);\n    end",
                ("leaf x1(a, b);", 10),
                format!(
                    "parameter 'arr[0]' of instance 'x1' (module 'leaf') and variable \
                     'x1__arr[0]' of block 'tb' of module 'top' both have the name 'x1__arr[0]' \
                     {module_item}"
                ),
            ),
            (
                "analog begin : tb\n        begin : inner\n            parameter real x1__g = \
                 3.0;\n            I(a, b) <+ x1__g * V(a, b);\n        end\n    end\n    scal x1(a, b);",
                ("scal x1(a, b);", 10),
                format!(
                    "parameter 'g' of instance 'x1' (module 'scal') and parameter 'x1__g' of \
                     block 'inner' of module 'top' both have the name 'x1__g' {module_item}"
                ),
            ),
            (
                "mid x3(a, b);\n    analog begin : tb\n        real x3__y__arr[0:1];\n        \
                 x3__y__arr[0] = 1.0;\n        I(a, b) <+ x3__y__arr[0] * V(a, b);\n    end",
                ("mid x3(a, b);", 9),
                format!(
                    "array parameter 'arr' of instance 'x3.y' (module 'leaf') and array variable \
                     'x3__y__arr' of block 'tb' of module 'top' both have the name 'x3__y__arr' \
                     {module_item}"
                ),
            ),
            (
                "scal x1(a, b);\n    analog begin : tb\n        I(a, b) <+ V(a, b);\n        begin : \
                 x1__g\n            I(a, b) <+ V(a, b);\n        end\n    end",
                ("scal x1(a, b);", 10),
                format!(
                    "parameter 'g' of instance 'x1' (module 'scal') and block 'x1__g' of block \
                     'tb' of module 'top' both have the name 'x1__g' {module_item}"
                ),
            ),
        ];
        for (items, (at, column), message) in &wrong {
            let source = array_params(items);
            let error = match CompilationDB::new_virtual(&source) {
                Ok(_) => panic!("{items} was accepted"),
                Err(error) => error.to_string(),
            };
            assert!(error.starts_with(&format!("{message}\n")), "{items}: {error}");
            assert_eq!(error.matches("-->").count(), 1, "{items}: {error}");
            let line = 1 + source.lines().position(|line| line.trim() == *at).unwrap();
            assert!(error.contains(&format!("--> /root.va:{line}:{column}\n")), "{items}: {error}");
        }

        // a variable of a function of `top`, and a name of a block that is no element
        let out = flattened(&array_params(
            "leaf x1(a, b);\n    analog function real f;\n        input x;\n        real x;\n        \
             real \\x1__arr[0] ;\n        begin\n            \\x1__arr[0]  = x;\n            f = \
             \\x1__arr[0] ;\n        end\n    endfunction\n    analog begin : tb\n        real \
             \\x1__arr[2] ;\n        \\x1__arr[2]  = f(x1.arr[0]);\n        I(a, b) <+ \\x1__arr[2]  * \
             V(a, b);\n    end",
        ));
        let top = module_of(&out, "top");
        for text in ["real \\x1__arr[0] ;", "real \\x1__arr[2] ;"] {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }
    }

    // A name of an inner scope of the module of an INSTANCE is refused in the same way where
    // it is the name that an item of that instance gets: the text of the instance is written
    // with those names (`g` is `x1__g`), and inside a block or a function of the instance
    // that declares `x1__g` it was the item of that scope. For a named block at any depth and
    // for an analog function (its variables, its arguments, its blocks), against the items
    // of the instance itself and, for a block, of the instances below it; at the
    // instantiation in the module that is flattened. A function sees the parameters and the
    // functions of its module alone.
    #[test]
    fn the_name_of_an_item_of_an_inner_scope_of_an_instance() {
        let module_item = "where the instances are flattened: rename the instance or that item \
                           of the module";
        // the module `inner` with `items`, the module `between` with an instance `y` of it
        // and `more`, and `top` with `inst`
        let source = |items: &str, more: &str, inst: &str| {
            format!(
                r#"`include "disciplines.vams"
module inner(p, n);
    inout p, n;
    electrical p, n;
    parameter real g = 1.0;
    parameter real arr[0:1] = '{{1.0, 2.0}};
    real v;
    {items}
endmodule
module between(p, n);
    inout p, n;
    electrical p, n;
    inner y(p, n);
    {more}
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    {inst}
endmodule
"#
            )
        };
        let block = |name: &str, decl: &str| {
            format!(
                "analog begin : {name}\n        {decl}\n        I(p, n) <+ g * V(p, n);\n    end"
            )
        };
        let function = |args: &str, decl: &str| {
            format!(
                "analog function real f;\n        input x{args};\n        real x;\n        {decl}\n        \
                 f = g * x;\n    endfunction\n    analog I(p, n) <+ f(V(p, n){});",
                if args.is_empty() { "" } else { ", 1.0" }
            )
        };
        // the items of `inner`, those of `between`, the instantiation of `top` and the
        // column of its instance, and the message
        let wrong = [
            (
                block("lb", "real \\x1__arr[0] ;"),
                String::new(),
                ("inner x1(a, b);", 11),
                format!(
                    "parameter 'arr[0]' of instance 'x1' (module 'inner') and variable \
                     'x1__arr[0]' of block 'lb' of module 'inner' both have the name 'x1__arr[0]' \
                     {module_item}"
                ),
            ),
            (
                "analog begin : lb\n        begin : x1__v\n            I(p, n) <+ g * V(p, n);\n        \
                 end\n    end"
                    .to_owned(),
                String::new(),
                ("inner x1(a, b);", 11),
                format!(
                    "variable 'v' of instance 'x1' (module 'inner') and block 'x1__v' of block \
                     'lb' of module 'inner' both have the name 'x1__v' {module_item}"
                ),
            ),
            (
                function(", x3__y__g", "real x3__y__g;"),
                String::new(),
                ("between x3(a, b);", 13),
                format!(
                    "parameter 'g' of instance 'x3.y' (module 'inner') and argument 'x3__y__g' of \
                     function 'f' of module 'inner' both have the name 'x3__y__g' {module_item}"
                ),
            ),
            (
                function("", "real x_1__arr[0:1];"),
                String::new(),
                ("inner x[0:1](a, b);", 11),
                format!(
                    "array parameter 'arr' of instance 'x[1]' (module 'inner') and array variable \
                     'x_1__arr' of function 'f' of module 'inner' both have the name 'x_1__arr' \
                     {module_item}"
                ),
            ),
            (
                "analog I(p, n) <+ g * V(p, n);".to_owned(),
                block("mb", "parameter real x3__y__g = 3.0;").replace("g *", "x3__y__g *"),
                ("between x3(a, b);", 13),
                format!(
                    "parameter 'g' of instance 'x3.y' (module 'inner') and parameter 'x3__y__g' \
                     of block 'mb' of module 'between' both have the name 'x3__y__g' {module_item}"
                ),
            ),
        ];
        for (items, more, (inst, column), message) in &wrong {
            let source = source(items, more, inst);
            let error = match CompilationDB::new_virtual(&source) {
                Ok(_) => panic!("{items} {more} was accepted"),
                Err(error) => error.to_string(),
            };
            assert!(error.starts_with(&format!("{message}\n")), "{items}: {error}");
            assert_eq!(error.matches("-->").count(), 1, "{items}: {error}");
            assert_eq!(error.matches("error: ").count(), 0, "{items}: {error}");
            let line = 1 + source.lines().position(|line| line.trim() == *inst).unwrap();
            assert!(error.contains(&format!("--> /root.va:{line}:{column}\n")), "{items}: {error}");
        }

        // What stays: the same module under another instance name, a variable of a function
        // with the flat name of a variable of its module (a function does not see it), a
        // function of the module between (a path is refused in a function), and a name that
        // the module of the instance has itself: the two are renamed together.
        // (the items of `inner`, those of `between`, the instantiation of `top`, and a
        // declaration of the flattened `top` with the number of times that it is there)
        let accepted = [
            (block("lb", "real x1__g;"), String::new(), "inner x2(a, b);", "real x1__g;", 1),
            // the variable `v` of the module and that of the function
            (function("", "real x1__v;"), String::new(), "inner x1(a, b);", "real x1__v;", 2),
            (
                "analog I(p, n) <+ g * V(p, n);".to_owned(),
                function("", "real x3__y__g;").replace("g * x", "x3__y__g * x"),
                "between x3(a, b);",
                "real x3__y__g;",
                1,
            ),
            (
                format!("parameter real x1__g = 5.0;\n    {}", block("lb", "real x1__g;")),
                String::new(),
                "inner x1(a, b);",
                "real x1__x1__g;",
                1,
            ),
        ];
        for (items, more, inst, text, count) in &accepted {
            let out = flattened(&source(items, more, inst));
            let top = module_of(&out, "top");
            assert_eq!(top.matches(text).count(), *count, "{text}: {top}");
        }
    }

    // A named block declares names of its own, and such a name hides what is declared
    // around it. One that is spelled like a port of its module was written as the net at
    // the port (`real a;` for `real p;`, beside the `real a;` of the block around it), and
    // one that is spelled like the net at a port was that net where the block reads the
    // port (`I(a, b) <+ b * V(a, b);` with the variable `b`).
    #[test]
    fn the_names_of_the_inner_scopes_of_an_instance_and_its_ports() {
        let source = |above: &str| {
            format!(
                r#"`include "disciplines.vams"
module inner(p, n);
    inout p, n;
    electrical p, n;
    real keep;
    analog begin
        begin : lb
            real a;
            a = 7.0;
            begin : in
                real p;
                p = 3.0;
                keep = a + 10.0 * p;
            end
        end
        begin : lc
            real b;
            b = 1.0;
            I(p, n) <+ b * V(p, n);
        end
        I(p, n) <+ keep * V(p, n);
    end
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    {above}
    inner x1(a, b);
endmodule
"#
            )
        };
        let out = flattened(&source(""));
        let top = module_of(&out, "top");
        // the name that hides the port, and the one of the block around it that the block
        // does not meet: as they are written
        let stays = ["real a;", "a = 7.0;", "real p;", "p = 3.0;", "x1__keep = a + 10.0 * p;"];
        // the name that the net at the port `n` is spelled like, in the block that reads it:
        // with a name that ends with a piece which no name of the file has
        let renamed = |h: &str| {
            ["real x1__b__H;", "x1__b__H = 1.0;", "I(a, b) <+ x1__b__H * V(a, b);"]
                .map(|text| text.replace('H', h))
        };
        let rest = ["I(a, b) <+ x1__keep * V(a, b);"];
        for text in
            stays.iter().copied().chain(renamed("h0").iter().map(String::as_str)).chain(rest)
        {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }
        assert!(!top.contains("real b;"), "{top}");

        // a variable `x1__b` of the module above is another thing, and beside a name of
        // the file that has `h0` the piece is `h1`
        let out = flattened(&source("real x1__b, xh0;"));
        let top = module_of(&out, "top");
        let above = ["real x1__b, xh0;"];
        for text in
            stays.iter().copied().chain(renamed("h1").iter().map(String::as_str)).chain(above)
        {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }

        // a comment is text: the characters U+0004 and U+0001 in two of them, around a
        // statement of the block that reads the port and around the block that hides it
        let comments = source("")
            .replace(
                "            b = 1.0;",
                "            // \u{4} \u{1}\n            b = 1.0;\n            // \u{4} \u{1}",
            )
            .replace("                real p;", "                real p; // \u{4} \u{1}");
        let out = flattened(&comments);
        let top = module_of(&out, "top");
        for text in
            stays.iter().copied().chain(renamed("h0").iter().map(String::as_str)).chain(rest)
        {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }
        assert_eq!(top.matches("// \u{4} \u{1}\n").count(), 3, "{top}");

        // `$root` in front of the name of the module is a path as without it: the name
        // behind the block is the name of the block, with its new name where it has one
        let rooted = source("").replace(
            "I(p, n) <+ keep * V(p, n);",
            "I(p, n) <+ (keep + $root.inner.lb.in.p + inner.lb.in.p + $root.inner.lc.b) * V(p, n);",
        );
        let out = flattened(&rooted);
        let top = module_of(&out, "top");
        let read = "I(a, b) <+ (x1__keep + $root.top.x1__lb.in.p + top.x1__lb.in.p + \
                    $root.top.x1__lc.x1__b__h0) * V(a, b);";
        assert_eq!(top.matches(read).count(), 1, "{top}");
    }

    // The flattened text is the text of the syntax tree, read once more. The preprocessor
    // dropped the blank behind the call of a macro and behind an argument in the text of a
    // macro: `g=1.0 from[0.0:10.0]` of a parameter macro was `g=1.0from[0.0:10.0]` in that
    // text, and a file that is compiled alone failed with an instantiation in it.
    #[test]
    fn macros_of_a_flattened_file_keep_their_blanks() {
        let source = r#"`include "disciplines.vams"
`define MPRcc(nam,def,uni,lwr,upr,des) (*units=uni, desc=des*) parameter real nam=def from[lwr:upr];
`define T real
`define N scale
`define TWO 2.0
`define ASSIGN(v, e) v = e
module leaf(p, n);
    inout p, n;
    electrical p, n;
    `MPRcc(g,1.0m,"S",0.0,10.0,"conductance")
    `MPRcc(k,`TWO,"",0.0,`TWO * 5,"factor")
    `T `N;
    analog begin
        `ASSIGN(`N, `TWO) ;
        if (g > 0) `ASSIGN(scale, k) ; else scale = 1.0;
        I(p, n) <+ `N * g * V(p, n);
    end
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    leaf x1(a, b);
    leaf #(.g(3m)) x2(a, b);
endmodule
"#;
        let db = CompilationDB::new_virtual(source).unwrap();
        assert_eq!(diagnosed(&db), (String::new(), true));
        let text = flattened(source);
        assert!(text.contains("x1__g=1.0m from[0.0:10.0];"), "{text}");
        assert!(text.contains("x2__k=2.0 from[0.0:2.0 * 5];"), "{text}");
        assert!(text.contains("real x1__scale;"), "{text}");
    }

    // The flattened text is read from the text that left the preprocessor: tokens that touch
    // there are kept apart. Before, `` `TYPE`VAR `` was `realy`, the comment that ends the
    // text of `G` took in the rest of its line, and a comment that ends the file without a
    // newline was read without an end.
    #[test]
    fn tokens_of_a_flattened_file_do_not_touch() {
        let source = "`include \"disciplines.vams\"
`define G 2.0m // the conductance
`define TYPE real
`define VAR y
`define NONE(x)
module leaf(p, n);
    inout p, n;
    electrical p, n;
    `TYPE`VAR;
    real`NONE(q)z;
    analog begin
        y = `G*V(p, n);
        z = 2`NONE(q)*y;
        I(p, n) <+ z;
    end
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    leaf x1(a, b);
endmodule // the end";
        let text = flattened(source);
        let top = &text[text.find("module top").unwrap()..];
        let words: Vec<&str> = top.split_whitespace().collect();
        let line = words.join(" ");
        assert!(line.contains("real x1__y;"), "{top}");
        assert!(line.contains("real x1__z;"), "{top}");
        assert!(line.contains("x1__y = 2.0m // the conductance *V(a, b);"), "{top}");
        assert!(line.contains("x1__z = 2*x1__y;"), "{top}");
        // the comment ends at its line
        assert!(top.contains("// the conductance\n"), "{top}");
    }

    // "Escaped identifiers shall start with the backslash character (\) and end with white
    // space" (Verilog-AMS 2023, 2.8.1): in the flattened text such a name has its white space
    // where another token follows it, also where it is the text of a macro. A name that is
    // made of the name of an instance and a name of its module is escaped where one of the
    // two is.
    #[test]
    fn escaped_identifiers_keep_their_white_space() {
        let source = r#"`include "disciplines.vams"
`define N \n$1
module leaf(p, n);
    inout p, n;
    electrical p, n;
    electrical \m+1 ;
    analog begin
        I(p, \m+1 ) <+ V(p, \m+1 );
        I(\m+1 , n) <+ V(\m+1 , n);
    end
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    electrical `N;
    leaf x1(a, `N), \x+2 (`N, b);
endmodule
"#;
        let text = flattened(source);
        let top = &text[text.find("module top").unwrap()..];
        let line = top.split_whitespace().collect::<Vec<_>>().join(" ");
        for piece in [
            r"electrical \n$1 ;",
            r"electrical \x1__m+1 ;",
            r"I(a, \x1__m+1 ) <+ V(a, \x1__m+1 );",
            r"I(\x1__m+1 , \n$1 ) <+ V(\x1__m+1 , \n$1 );",
            r"electrical \x+2__m+1 ;",
            r"I(\n$1 , \x+2__m+1 ) <+ V(\n$1 , \x+2__m+1 );",
            r"I(\x+2__m+1 , b) <+ V(\x+2__m+1 , b);",
        ] {
            assert!(line.contains(piece), "{piece}: {top}");
        }

        // a name with the text of a keyword is escaped, and the keyword is not renamed
        let source = r#"`include "disciplines.vams"
module leaf(p, n);
    inout p, n;
    electrical p, n;
    electrical \if ;
    analog begin
        if (1)
            I(p, \if ) <+ V(p, \if );
        I(\if , n) <+ V(\if , n);
    end
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    electrical \end ;
    leaf x1(a, \end ), x2(\end , b);
endmodule
"#;
        let text = flattened(source);
        let top = &text[text.find("module top").unwrap()..];
        let line = top.split_whitespace().collect::<Vec<_>>().join(" ");
        for piece in [
            r"if (1) I(a, x1__if ) <+ V(a, x1__if );",
            r"I(x1__if , \end ) <+ V(x1__if , \end );",
            r"I(x2__if , b) <+ V(x2__if , b);",
        ] {
            assert!(line.contains(piece), "{piece}: {top}");
        }
        assert_eq!(ident("if"), "\\if ");
        assert_eq!(ident("x1__if"), "x1__if");
        assert_eq!(ident("n$1"), "n$1");
        assert_eq!(ident("$1"), "\\$1 ");
        assert_eq!(ident("x+1__m"), "\\x+1__m ");
    }

    // "`__FILE__ expands to the name of the current input file", "`__LINE__ expands to the
    // current input line number" (Verilog-AMS 2023, 10.7): in a file with an instantiation
    // they are the name and the lines of the file as it was written, and not those of the
    // flattened text.
    #[test]
    fn file_and_line_of_a_flattened_file() {
        let source = r#"`include "disciplines.vams"
`define WHERE $strobe("%s:%d", `__FILE__, `__LINE__)
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter integer line = `__LINE__;
    analog begin
        `WHERE;
        I(p, n) <+ `__LINE__ * V(p, n);
    end
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    leaf x1(a, b);
    analog I(a, b) <+ `__LINE__ * V(a, b);
endmodule
"#;
        let text = flattened(source);
        let top = &text[text.find("module top").unwrap()..];
        assert!(top.contains("parameter integer x1__line = 6;"), "{top}");
        assert!(top.contains(r#"$strobe("%s:%d", "/root.va", 8)"#), "{top}");
        assert!(top.contains("I(a, b) <+ 9 * V(a, b);"), "{top}");
        assert!(top.contains("analog I(a, b) <+ 16 * V(a, b);"), "{top}");
        assert!(!text.contains("__LINE__") && !text.contains("__FILE__"), "{text}");
    }

    /// Modules with their text in front of them: `leaf` has `filter` in its analog block,
    /// `top` and `over` have an instance of `leaf`, `over` one of `top` too
    fn transition_hierarchy(front: [&str; 4], filter: &str) -> String {
        let [alone, leaf, top, over] = front;
        format!(
            r#"`include "disciplines.vams"
{alone}
module alone(p, n);
    inout p, n;
    electrical p, n;
    analog I(p, n) <+ transition(V(p, n));
endmodule
// a comment in front of the directive
{leaf}
// and one behind it
module leaf(p, n);
    inout p, n;
    electrical p, n;
    parameter real tr = 0;
    analog function real transition_gain;
        input x;
        real x;
        transition_gain = 2 * x;
    endfunction
    analog I(p, n) <+ {filter};
endmodule
{top}
module top(a, b);
    inout a, b;
    electrical a, b;
    leaf x1(a, b);
    analog I(a, b) <+ transition(V(a, b), 1n);
endmodule
{over}
module over(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    top x1(a, c);
    leaf x2(c, b);
endmodule
"#
        )
    }

    /// The default transition time of every module of `db`, by its name
    fn transition_times(db: &CompilationDB) -> Vec<(String, Option<f64>)> {
        let mut times: Vec<_> = db
            .compilation_unit()
            .modules(db)
            .into_iter()
            .map(|module| (module.name(db), module.default_transition(db)))
            .collect();
        times.sort_by(|a, b| a.0.cmp(&b.0));
        times
    }

    // "the default rise and fall times for a transition filter are derived from the
    // transition_time value of the directive which immediately precedes the transition
    // filter." (Verilog-AMS 2023, 10.3) The flattened text is made of the syntax tree, which
    // has no compiler directive: every transition filter of a file with an instantiation
    // lost the time of its directive.
    #[test]
    fn default_transition_of_a_flattened_file() {
        let expect = |front: [&str; 4], times: [Option<f64>; 4]| {
            let source = transition_hierarchy(front, "transition(V(p, n))");
            let db = CompilationDB::new_virtual(&source).unwrap();
            assert_eq!(diagnosed(&db), (String::new(), true), "{front:?}");
            let names = ["alone", "leaf", "over", "top"];
            let expected: Vec<_> = names.iter().map(|name| name.to_string()).zip(times).collect();
            assert_eq!(transition_times(&db), expected, "{front:?}");
        };
        // no directive: the simulator decides, as it does for a time of zero
        expect(["", "", "", ""], [None; 4]);
        expect(["`default_transition 0", "", "", ""], [None; 4]);
        // one directive for the hierarchy; the module in front of it has none
        expect(
            ["", "`default_transition 10n", "", ""],
            [None, Some(10.0 * 1e-9), Some(10.0 * 1e-9), Some(10.0 * 1e-9)],
        );
        // the time is read back as it was: by the bits of the number
        for (text, time) in [
            ("1p", 1.0 * 1e-12),
            ("0.1n", 0.1 * 1e-9),
            ("3.3u", 3.3 * 1e-6),
            ("1.0e-9/3", 1.0e-9 / 3.0),
            ("123456789.125", 123456789.125),
            ("1e300", 1e300),
            ("4.9e-324", 4.9e-324),
        ] {
            let directive = format!("`default_transition {text}");
            expect(
                ["`default_transition 7", &directive, "", ""],
                [Some(7.0), Some(time), Some(time), Some(time)],
            );
        }
        // the same time, written twice and in two ways
        expect(
            ["`default_transition 1u", "`default_transition 2n", "`default_transition 2e-9", ""],
            [Some(1.0 * 1e-6), Some(2.0 * 1e-9), Some(2e-9), Some(2e-9)],
        );
        assert_eq!(2.0 * 1e-9, 2e-9);
    }

    // A module of a hierarchy that follows another directive than the module that has its
    // instance: its transition filters would get the time of that module.
    #[test]
    fn default_transition_times_of_a_hierarchy_differ() {
        let filter = "transition(V(p, n))";
        let leaf_top = "module 'leaf' has a transition filter without a rise time and follows `default_transition \
                        1e-9; module 'top', which has an instance of it, follows \
                        `default_transition 5e-9";
        let wrong = [
            (["", "`default_transition 1n", "`default_transition 5n", ""], leaf_top),
            (
                ["", "", "`default_transition 5n", ""],
                "module 'leaf' has a transition filter without a rise time and follows no `default_transition; \
                 module 'top', which has an instance of it, follows `default_transition 5e-9",
            ),
            (
                ["", "`default_transition 1n", "`default_transition 0", ""],
                "module 'leaf' has a transition filter without a rise time and follows `default_transition 1e-9; \
                 module 'top', which has an instance of it, follows no `default_transition",
            ),
            (
                ["", "`default_transition 1n", "", "`default_transition 1p"],
                "module 'top' has a transition filter without a rise time and follows `default_transition 1e-9; \
                 module 'over', which has an instance of it, follows `default_transition 1e-12",
            ),
        ];
        for (front, message) in wrong {
            let error = match CompilationDB::new_virtual(&transition_hierarchy(front, filter)) {
                Ok(_) => panic!("{front:?} was accepted"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{front:?}: {error}");
            assert!(error.contains("put both modules behind the same `default_transition"));
        }
        // 'over' has instances of both: each is named once
        let source = transition_hierarchy(wrong[3].0, filter);
        let error = CompilationDB::new_virtual(&source).err().unwrap().to_string();
        assert_eq!(error.matches("which has an instance of it").count(), 2, "{error}");
        assert!(error.contains("module 'leaf' has a transition filter"), "{error}");
        assert!(error.contains("as a positive number"), "{error}");

        // a filter whose rise and fall time can both be zero, or are not there
        let front =
            ["", "`default_transition 1n", "`default_transition 5n", "`default_transition 5n"];
        for filter in [
            "transition(V(p, n), 1n)",
            "transition(V(p, n), 1n, 0)",
            "transition(V(p, n), 1n, 0.0, 0e3)",
            "transition(V(p, n), 1n, 0.000n)",
            "transition(V(p, n), max(1n, 2n), tr)",
            "transition(V(p, n), 0, -1n)",
            "transition(V(p, n), 0, 2 * 1n)",
            "transition(V(p, n), 0, (1n))",
            "transition(V(p, n), 0, 1n, tr) + transition(V(p, n))",
            "transition(transition(V(p, n), 0, 1n))",
        ] {
            match CompilationDB::new_virtual(&transition_hierarchy(front, filter)) {
                Ok(_) => panic!("{filter} was accepted"),
                Err(error) => assert!(error.to_string().contains(leaf_top), "{filter}: {error}"),
            }
        }

        // a module without such a filter follows any directive: no filter, a name that is no
        // call, and a rise or a fall time that is written as a positive number
        for filter in [
            "V(p, n)",
            "V(p, n) * 2 /* transition( */",
            "transition_gain(V(p, n))",
            "transition(V(p, n), 0, 1n)",
            "transition(V(p, n), max(1n, 2n), 2.5e-9, tr)",
            "transition(V(p, n), 0, tr, 3)",
            "transition(V(p, n), 0, 0, 0.001p)",
            "transition(V(p, n) > 0.5 ? max(1, 2) : $abstime, tr, 1E-9 /* rise */, tr, 1p)",
            "transition(transition(V(p, n), 0, 1n), 0, 2n)",
        ] {
            match CompilationDB::new_virtual(&transition_hierarchy(front, filter)) {
                Ok(db) => assert_eq!(diagnosed(&db), (String::new(), true), "{filter}"),
                Err(error) => panic!("{filter}: {error}"),
            }
        }
        // a time of zero and no directive are the same: the simulator decides
        let front = ["`default_transition 0", "", "`default_transition 0.0", ""];
        let db = CompilationDB::new_virtual(&transition_hierarchy(front, filter)).unwrap();
        assert_eq!(diagnosed(&db), (String::new(), true));
    }

    // "Inside any module, each module instance and named begin-end block define a new
    // branch of the hierarchy." "Each node in the hierarchical name tree is treated as a
    // separate scope with respect to identifiers." (Verilog-AMS 2023, 6.7) The named block
    // of an instance has the name of the instance in front of its own, as the other items
    // of the instance have: before, two instances of a module with a named block were two
    // blocks of one name. The name of an attribute is no name of the module: before, a
    // parameter `desc` took the attribute `desc` of every item with it. The net of a port
    // that is left open has a name that nothing else has.
    #[test]
    fn names_of_an_instance() {
        let source = r#"`include "disciplines.vams"
module leaf(p, n, q);
    inout p, n, q;
    electrical p, n, q;
    electrical open__q;
    (* desc = "conductance", units = "S" *) parameter real desc = 1.0;
    (* type = "instance" *) parameter real type = 2.0;
    analog begin : blk
        real loc;
        loc = desc * type * V(p, open__q);
        I(p, open__q) <+ loc;
        I(open__q, n) <+ V(open__q, n);
    end
    analog I(q, n) <+ 1e-3 * blk.loc;
endmodule
module top(a, b);
    inout a, b;
    electrical a, b;
    leaf x1(a, b), x2(b, a);
    analog begin : blk
        I(a, b) <+ V(a, b);
    end
endmodule
"#;
        let out = flattened(source);
        let top = module_of(&out, "top");
        for text in [
            "analog begin : x1__blk",
            "analog begin : x2__blk",
            "analog begin : blk",
            "analog I(x1__open__q_, b) <+ 1e-3 * x1__blk.loc;",
            "analog I(x2__open__q_, a) <+ 1e-3 * x2__blk.loc;",
            "electrical x1__open__q;",
            "electrical x1__open__q_;",
            r#"(* desc = "conductance", units = "S" *) parameter real x1__desc = 1.0;"#,
            r#"(* type = "instance" *) parameter real x2__type = 2.0;"#,
            "loc = x2__desc * x2__type * V(b, x2__open__q);",
        ] {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }
    }

    // What `Hierarchy` says of the places of a flattened file, for `%m`: at every name of
    // a named block and of an analog function in the text, the name that is written there,
    // the instance whose text it is (nothing for the module itself) and the name in the
    // source where the flattening wrote another one (`-` where it did not). A name of the
    // module of an instance has the names of the instances in front of its own; the block
    // `p` in a block of `leaf` has a name of its own kind, since the port `q` is written
    // as the net `p` there; `x1__lb2` is a name of the source. The text has no mark.
    #[test]
    fn the_hierarchy_of_a_flattened_file() {
        let source = r#"`include "disciplines.vams"
module leaf(q, r);
    inout q, r;
    electrical q, r;
    analog function real f;
        input x;
        real x;
        begin : fb
            f = x;
        end
    endfunction
    analog begin : lb
        begin : p
            I(q, r) <+ f(V(q, r));
        end
    end
endmodule
module mid(p, n);
    inout p, n;
    electrical p, n;
    leaf x1(p, n);
    leaf z[0:1](p, n);
    analog begin : own
        begin : x1__lb2
            I(p, n) <+ V(p, n);
        end
    end
endmodule
module outer(p, n);
    inout p, n;
    electrical p, n;
    mid y1(p, n);
endmodule
"#;
        let db = CompilationDB::new_virtual(source).unwrap();
        assert_eq!(db.compilation_unit().test_diagnostics(&db), "");
        let out = db.parse(db.compilation_unit().root_file()).tree().syntax().text().to_string();
        assert!(!out.contains(|c: char| c.is_control() && !c.is_whitespace()), "{out}");
        let mut found = Vec::new();
        for intro in ["begin : ", "function real "] {
            for (at, _) in out.match_indices(intro) {
                let at = at + intro.len();
                let written = out[at..].split([';', '\n']).next().unwrap();
                let place = TextSize::from(at as u32);
                let (instance, name) = (db.hierarchy().instance(place), db.hierarchy().name(place));
                found.push((at, format!("{written} | {instance} | {}", name.unwrap_or("-"))));
            }
        }
        found.sort();
        let found: Vec<&str> = found.iter().map(|(_, line)| &**line).collect();
        let hand = [
            // module leaf
            "f |  | -",
            "fb |  | -",
            "lb |  | -",
            "p |  | -",
            // module mid
            "x1__f | x1 | f",
            "fb | x1 | -",
            "x1__lb | x1 | lb",
            "x1__p__h0 | x1 | p",
            "z_0__f | z[0] | f",
            "fb | z[0] | -",
            "z_0__lb | z[0] | lb",
            "z_0__p__h0 | z[0] | p",
            "z_1__f | z[1] | f",
            "fb | z[1] | -",
            "z_1__lb | z[1] | lb",
            "z_1__p__h0 | z[1] | p",
            "own |  | -",
            "x1__lb2 |  | -",
            // module outer
            "y1__x1__f | y1.x1 | f",
            "fb | y1.x1 | -",
            "y1__x1__lb | y1.x1 | lb",
            "y1__x1__p__h0 | y1.x1 | p",
            "y1__z_0__f | y1.z[0] | f",
            "fb | y1.z[0] | -",
            "y1__z_0__lb | y1.z[0] | lb",
            "y1__z_0__p__h0 | y1.z[0] | p",
            "y1__z_1__f | y1.z[1] | f",
            "fb | y1.z[1] | -",
            "y1__z_1__lb | y1.z[1] | lb",
            "y1__z_1__p__h0 | y1.z[1] | p",
            "y1__own | y1 | own",
            "x1__lb2 | y1 | -",
        ];
        assert_eq!(found, hand, "{out}");
        // behind the text of an instance the place is the module's again
        let end = TextSize::of(out.as_str());
        assert_eq!(db.hierarchy().instance(end), "");
    }

    // The items of an instance are items of the module that has it where the instances
    // are flattened, and two of them can have one name there: that is said at the
    // instantiation, once, and not as an error of the flattened text.
    #[test]
    fn a_name_of_two_items_is_refused_at_the_instantiation() {
        let block = "analog begin : blk\n        I(p, n) <+ g * V(p, n);\n    end";
        let leaf = hierarchy("", "").replace("analog I(p, n) <+ g * V(p, n);", block);
        let wrong = [
            (
                "real x1__g;\n    leaf x1(a, b);",
                "leaf x1(a, b);",
                "parameter 'g' of instance 'x1' (module 'leaf') and variable 'x1__g' of module \
                 'top' both have the name 'x1__g' where the instances are flattened: rename the \
                 instance or that item of the module",
            ),
            (
                "leaf x_0(a, b);\n    leaf x[0:1](c, b);",
                "leaf x[0:1](c, b);",
                "parameter 'g' of instance 'x[0]' (module 'leaf') and parameter 'g' of instance \
                 'x_0' (module 'leaf') both have the name 'x_0__g' where the instances are \
                 flattened: rename one of the two instances",
            ),
            (
                "leaf x1(a, b);\n    electrical x1__blk;",
                "leaf x1(a, b);",
                "block 'blk' of instance 'x1' (module 'leaf') and net 'x1__blk' of module 'top' \
                 both have the name 'x1__blk'",
            ),
        ];
        for (items, at, message) in wrong {
            let source = leaf
                .replace("    \n    analog begin\n", &format!("    {items}\n    analog begin\n"));
            assert!(source.contains(items), "{source}");
            let error = match CompilationDB::new_virtual(&source) {
                Ok(_) => panic!("{items} was accepted"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{items}: {error}");
            assert_eq!(error.matches("-->").count(), 1, "{items}: {error}");
            let line = 1 + source.lines().position(|line| line.trim() == at).unwrap();
            assert!(error.contains(&format!("--> /root.va:{line}:")), "{items}: {error}");
        }

        // A vector branch of an instance has the name of the instance in front of its own,
        // as a branch between two nets has: an item of that name in the module that has
        // the instance is the one error, at the instantiation.
        let vector =
            "`include \"disciplines.vams\"\nmodule leaf(a, b);\n    inout [0:1] a, b;\n    \
                      electrical [0:1] a, b;\n    branch (a, b) br;\n    analog I(br[0]) <+ \
                      V(br[0]);\nendmodule\nmodule top(a, b);\n    inout [0:1] a, b;\n    \
                      electrical [0:1] a, b;\n    ITEMS\nendmodule\n";
        for (items, other) in [
            ("real x1__br;\n    leaf x1(a, b);", "variable 'x1__br'"),
            ("leaf x1(a, b);\n    branch (a[0], b[1]) x1__br;", "branch 'x1__br'"),
            ("branch (b, a) x1__br;\n    leaf x1(a, b);", "vector branch 'x1__br'"),
        ] {
            let source = vector.replace("ITEMS", items);
            let error = match CompilationDB::new_virtual(&source) {
                Ok(_) => panic!("{items} was accepted"),
                Err(error) => error.to_string(),
            };
            let message = format!(
                "vector branch 'br' of instance 'x1' (module 'leaf') and {other} of module 'top' \
                 both have the name 'x1__br' where the instances are flattened: rename the \
                 instance or that item of the module\n"
            );
            assert!(error.starts_with(&message), "{items}: {error}");
            assert_eq!(error.matches("-->").count(), 1, "{items}: {error}");
            assert_eq!(error.matches("error: ").count(), 0, "{items}: {error}");
            let line = 1 + source.lines().position(|line| line.trim() == "leaf x1(a, b);").unwrap();
            assert!(error.contains(&format!("--> /root.va:{line}:")), "{items}: {error}");
        }
    }

    const PATHS: &str = r#"`include "disciplines.vams"
module leaf(p, n, d);
    inout p, n;
    inout [0:1] d;
    electrical p, n, mid;
    electrical [0:1] d, w;
    parameter real g = 1.0;
    branch (p, mid) br;
    analog function real f;
        input x;
        real x;
        f = leaf.g * x;
    endfunction
    analog begin : blk
        parameter real k = 3.0;
        I(br) <+ leaf.g * V(leaf.p, leaf.mid) + ($param_given(leaf.g) ? 1.0 : 2.0) * V(leaf.d[1], n);
        I(mid, n) <+ leaf.blk.k * V(mid, n) + f(V(w[0], w[1]));
    end
endmodule
module midm(p, n, w);
    inout p, n;
    inout [0:1] w;
    electrical p, n;
    electrical [0:1] v, w;
    leaf #(.g(4.0)) y(p, n, v);
    analog I(p, n) <+ y.g * V(y.mid, n) + V(y.w[1], w[1]) + V(midm.w[0], y.d[0]);
endmodule
module top(a, b, c);
    inout a, b, c;
    electrical a, b, c;
    electrical [0:1] u;
    ITEMS
endmodule
"#;

    // "Any named object can be referenced uniquely in its full form by concatenating the
    // names of the module instance or named blocks that contain it." (Verilog-AMS 2023,
    // 6.7): a path into an instance is the name that its item has where the instances are
    // flattened, and the net that a port of the instance is connected to.
    #[test]
    fn paths_into_instances() {
        let items = "analog I(a, c) <+ x1.g * V(x1.mid, b) + V(x1 . w [ 1 ], c);
    leaf #(.g(2.0)) x1(a, b, u);
    midm y1(a, c, u);
    branch (x1.mid, x1.d[1]) hb;
    analog begin
        I(hb) <+ x1.blk.k * V(x1.p, x1.n) + x1.f(V(x1.br)) + I(top.x1.br) + V($root.top.x1.d[0]);
        I(a, b) <+ y1.y.g * V(y1.y.mid, y1.y.d[1]) + V(y1.v[0], top.y1.y.w[1]);
    end";
        let out = flattened(&PATHS.replace("ITEMS", items));
        let top = module_of(&out, "top");
        for text in [
            "analog I(a, c) <+ x1__g * V(x1__mid, b) + V(x1__w [ 1 ], c);",
            "branch (x1__mid, u[1]) hb;",
            "I(hb) <+ x1__blk.k * V(a, b) + x1__f(V(x1__br)) + I(top.x1__br) + V($root.top.u[0]);",
            "I(a, b) <+ y1__y__g * V(y1__y__mid, y1__v[1]) + V(y1__v[0], top.y1__y__w[1]);",
            // the paths of the module of an instance: into its instance, and those that
            // start with the name of that module
            // a bus of an instance has the name of a bus port of the module
            "analog I(a, c) <+ y1__y__g * V(y1__y__mid, c) + V(y1__y__w[1], u[1]) + V(top.u[0], \
             y1__v[0]);",
            "x1__f = top.x1__g * x;",
            "I(x1__br) <+ top.x1__g * V(top.a, top.x1__mid) + (1 ? 1.0 : 2.0) * V(top.u[1], b);",
            "I(x1__mid, b) <+ top.x1__blk.k * V(x1__mid, b) + x1__f(V(x1__w[0], x1__w[1]));",
            "y1__y__f = top.y1__y__g * x;",
        ] {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }
        // every module of the file is flattened for itself
        let midm = module_of(&out, "midm");
        for text in [
            "analog I(p, n) <+ y__g * V(y__mid, n) + V(y__w[1], w[1]) + V(midm.w[0], v[0]);",
            "y__f = midm.y__g * x;",
        ] {
            assert_eq!(midm.matches(text).count(), 1, "{text}: {midm}");
        }
        assert!(!out.contains(MARK), "{out}");
    }

    // "Hierarchical names consist of instance names separated by periods, where an
    // instance name can be an array element." (Verilog-AMS 2023, 6.7): a name with an
    // index in front of a period is the element of an array of instances that has this
    // number, and its items have the names of that element.
    #[test]
    fn paths_into_the_elements_of_an_array_of_instances() {
        let items = "analog I(a, c) <+ x[1].g * V(x[0].mid, b) + V(x [ -0 ] . w [ 1 ], c);
    leaf #(.g(2.0)) x[0:1](a, b, u), z[-1:-1](a, c, u), t[1_0:9](c, b, u);
    midm y[2:1](a, c, u);
    arrm r1(a, b);
    branch (x[0].mid, x[1].d[1]) hb;
    analog begin
        I(hb) <+ x[1].blk.k * V(x[0].p, x[1].n) + x[0].f(V(x[1].br)) + I(top.x[0].br) + V($root.top.x[1].d[0]);
        I(a, b) <+ y[2].y.g * V(y[1].y.mid, y[2].y.d[1]) + V(y[1].v[0], top.y[2].y.w[1]);
        I(a, c) <+ z[-1].g * V(z[ - 1 ].mid, top.z/* the last */[-1]/* one */.w[0]) + r1.e[+3].g * V(r1.e[3].mid, r1.e[4].w[1]);
        I(c, b) <+ t[1_0].g * V(t[9].mid, t[10].mid);
    end";
        let arrm = "module arrm(p, n);
    inout p, n;
    electrical p, n;
    electrical [0:1] v;
    leaf e[4:3](p, n, v);
    analog I(p, n) <+ e[3].g * V(e[4].mid, n) + V(arrm.e[3].w[1], e[4].d[0]);
endmodule
module top(";
        let out = flattened(&PATHS.replace("ITEMS", items).replace("module top(", arrm));
        let top = module_of(&out, "top");
        for text in [
            "analog I(a, c) <+ x_1__g * V(x_0__mid, b) + V(x_0__w [ 1 ], c);",
            "branch (x_0__mid, u[1]) hb;",
            "I(hb) <+ x_1__blk.k * V(a, b) + x_0__f(V(x_1__br)) + I(top.x_0__br) + \
             V($root.top.u[0]);",
            "I(a, b) <+ y_2__y__g * V(y_1__y__mid, y_2__v[1]) + V(y_1__v[0], top.y_2__y__w[1]);",
            "I(a, c) <+ z_m1__g * V(z_m1__mid, top.z_m1__w[0]) + r1__e_3__g * V(r1__e_3__mid, \
             r1__e_4__w[1]);",
            "I(c, b) <+ t_10__g * V(t_9__mid, t_10__mid);",
            // the paths of the module of an instance into the elements of its array
            "analog I(a, b) <+ r1__e_3__g * V(r1__e_4__mid, b) + V(top.r1__e_3__w[1], r1__v[0]);",
            "x_0__f = top.x_0__g * x;",
            "x_1__f = top.x_1__g * x;",
            "z_m1__f = top.z_m1__g * x;",
            "y_2__y__f = top.y_2__y__g * x;",
            "r1__e_4__f = top.r1__e_4__g * x;",
        ] {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }
        // every module of the file is flattened for itself
        let arrm = module_of(&out, "arrm");
        let text = "analog I(p, n) <+ e_3__g * V(e_4__mid, n) + V(arrm.e_3__w[1], v[0]);";
        assert_eq!(arrm.matches(text).count(), 1, "{text}: {arrm}");
        assert!(!out.contains(MARK), "{out}");
    }

    // What the text of a module does not say, and what a parameter cannot refer to: said
    // with the names of the source, and not as an error of the flattened text.
    #[test]
    fn paths_that_are_refused_where_the_instances_are_flattened() {
        let wrong = [
            (
                "leaf #(.g(2.0 * x2.g)) x1(a, b, u);\n    leaf x2(a, c, u);",
                Some("leaf #(.g(2.0 * x2.g)) x1(a, b, u);"),
                "the value of the parameter 'g' refers into the instance 'x2', which is written \
                 behind this instantiation: a parameter refers to what is written before it",
            ),
            (
                "leaf #(.g(2.0 * x1.g)) x1(a, b, u);",
                Some("leaf #(.g(2.0 * x1.g)) x1(a, b, u);"),
                "the value of the parameter 'g' refers into the instance 'x1', which is written \
                 behind this instantiation",
            ),
            (
                "leaf #(.g(2.0 * x[1].g)) x1(a, b, u);\n    leaf x[0:1](a, c, u);",
                Some("leaf #(.g(2.0 * x[1].g)) x1(a, b, u);"),
                "the value of the parameter 'g' refers into the instance 'x[1]', which is \
                 written behind this instantiation: a parameter refers to what is written \
                 before it",
            ),
            (
                "leaf #(.g(2.0 * x[0].g)) x[0:1](a, b, u);",
                Some("leaf #(.g(2.0 * x[0].g)) x[0:1](a, b, u);"),
                "the value of the parameter 'g' refers into the instance 'x[0]', which is \
                 written behind this instantiation",
            ),
            (
                "leaf x1(a, b, u);\n    analog begin : outer\n        begin : x1\n            \
                 parameter real g = 7.0;\n        end\n        I(a, c) <+ x1.g * V(a, c);\n    end",
                None,
                "a path of module 'top' starts with 'x1', which is an instance of it and a named \
                 block in a block of the module: rename one of the two",
            ),
        ];
        for (items, at, message) in wrong {
            let source = PATHS.replace("ITEMS", items);
            let error = match CompilationDB::new_virtual(&source) {
                Ok(_) => panic!("{items} was accepted"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{items}: {error}");
            assert_eq!(error.matches("error: ").count(), 0, "{items}: {error}");
            if let Some(at) = at {
                let line = 1 + source.lines().position(|line| line.trim() == at).unwrap();
                assert!(error.contains(&format!("--> /root.va:{line}:")), "{items}: {error}");
            }
        }

        // a named block of that name which no path starts with is no reason to refuse
        let items = "leaf x1(a, b, u);\n    analog begin : outer\n        begin : x1\n            \
                     parameter real g = 7.0;\n        end\n        I(a, c) <+ outer.x1.g * V(a, \
                     c);\n    end";
        let out = flattened(&PATHS.replace("ITEMS", items));
        assert!(out.contains("I(a, c) <+ outer.x1.g * V(a, c);"), "{out}");
    }

    /// `leaf(a, b, c)` with the bus port `a` of the range `range`, the bus port `b` of three
    /// nets, the port `c`, the genvar `i`, and `items`
    fn vector_leaf(range: &str, items: &str) -> String {
        format!(
            "`include \"disciplines.vams\"\nmodule leaf(a, b, c);\n    inout {range} a;\n    \
             inout [0:2] b;\n    inout c;\n    electrical {range} a;\n    electrical [0:2] b;\n    \
             electrical c;\n    genvar i;\n    {items}\nendmodule\n"
        )
    }

    /// `top` with the buses `p` and `q` (`[0:2]`), `r` (`[2:0]`) and `s` (`[0:5]`), the nets
    /// `c` and `d`, and `items`
    fn vector_top(items: &str) -> String {
        format!(
            "module top(p, q, r, s, c, d);\n    inout [0:2] p, q;\n    inout [2:0] r;\n    \
             inout [0:5] s;\n    inout c, d;\n    electrical [0:2] p, q;\n    \
             electrical [2:0] r;\n    electrical [0:5] s;\n    electrical c, d;\n    \
             {items}\nendmodule\n"
        )
    }

    /// The last statement of `top` in the tests of a vector branch in an instance: the lines
    /// behind it are the nets of the ports that are nets of an instance, and their ties
    const OWN: &str = "analog I(c, d) <+ V(c, d);";

    /// Flattens `leaf` and [`vector_top`] with `insts` and [`OWN`]. The module `top` has each
    /// of `lines` once, and `nets` are its lines behind [`OWN`]: nothing else is written for
    /// the ports of the instances. The modules in front of `top` are what they were.
    fn vector_instance(leaf: &str, insts: &str, lines: &[&str], nets: &[&str]) -> String {
        let out = flattened(&(leaf.to_owned() + &vector_top(&format!("{insts}\n    {OWN}"))));
        let top = module_of(&out, "top");
        for line in lines {
            assert_eq!(top.matches(line).count(), 1, "{insts}: {line}: {top}");
        }
        let all: Vec<&str> = top.lines().filter(|line| !line.trim().is_empty()).collect();
        let own = all.iter().position(|line| *line == OWN).unwrap();
        assert_eq!(all[own + 1..], *nets, "{insts}: {top}");
        assert_eq!(module_of(&out, "leaf"), module_of(leaf, "leaf"), "{insts}");
        out
    }

    fn strs(lines: &[String]) -> Vec<&str> {
        lines.iter().map(String::as_str).collect()
    }

    /// The bus `x1__a` of the instance `x1` and the ties of its bits `0`, `1` and `2` to
    /// `nets`: what is written for a bus port that is tied
    fn tied(bus: &str, range: &str, nets: [&str; 3]) -> Vec<String> {
        let mut lines = vec![format!("electrical {range} {bus};")];
        for (bit, net) in nets.iter().enumerate() {
            lines.push(format!("analog V({bus}[{bit}], {net}) <+ 0;"));
        }
        lines
    }

    // A module with a vector branch (`branch (a, b) br;` with a bus as a terminal,
    // Verilog-AMS 2023, 3.12) as the module of an instance. The instance means what the
    // declarations and the statements of its module mean in the module that has it, on the
    // nets that the instance connects the ports to: element k of `br` joins the k-th pair
    // from the left of the terminals as the module of the instance declares them. (Before,
    // the instantiation was refused: "a vector branch is not supported in an instance".)
    //
    // A terminal that is a bus port is written in one of two ways.
    // In place: where the bits of the port are bits of one bus of the module that has the
    // instance, in their order or against it, the terminal is that part of the bus, from
    // the net of the leftmost bit of the port to that of its rightmost one (`p[0:2]`,
    // `r[2:0]`). Nothing else is written: the port is its nets, as before.
    // Tied: with any other connection the port is a bus of the instance (`x1__a`), each bit
    // tied to its net by a potential of zero, and the terminal is that bus. A port that is
    // left open is the bus of the instance without a tie.
    #[test]
    fn vector_branch_in_an_instance() {
        // Two buses. The uses of the branch have the name of the branch of the instance,
        // and the index is what it was, with the names of the instance.
        let items = "branch (a, b) br;\n    analog for (i = 0; i < 3; i = i + 1) I(br[i]) <+ (i + \
                     1)*V(br[i]);";
        let two = vector_leaf("[0:2]", items);
        let uses = "analog for (x1__i = 0; x1__i < 3; x1__i = x1__i + 1) I(x1__br[x1__i]) <+ \
                    (x1__i + 1)*V(x1__br[x1__i]);";
        // in place: a bus, a bus that runs the other way, a part, a part against the bus,
        // and the bits of one bus in a concatenation, in its order and against it
        for (conn, branch) in [
            ("p, q, c", "branch (p[0:2], q[0:2]) x1__br;"),
            ("r, q, c", "branch (r[2:0], q[0:2]) x1__br;"),
            ("s[1:3], q, c", "branch (s[1:3], q[0:2]) x1__br;"),
            ("s[3:1], q, c", "branch (s[3:1], q[0:2]) x1__br;"),
            ("{p[0], p[1], p[2]}, q, c", "branch (p[0:2], q[0:2]) x1__br;"),
            ("{s[4], s[3], s[2]}, q, c", "branch (s[4:2], q[0:2]) x1__br;"),
            (".c(c), .b(r), .a(q)", "branch (q[0:2], r[2:0]) x1__br;"),
        ] {
            let out = vector_instance(&two, &format!("leaf x1({conn});"), &[branch, uses], &[]);
            assert!(!module_of(&out, "top").contains("x1__a"), "{conn}: {out}");
        }
        // tied: a concatenation of other nets, bits of two buses, the bits of one bus in
        // another order, and one net at every bit
        for (conn, nets) in [
            ("{d, p[0], s[5]}, q, c", ["d", "p[0]", "s[5]"]),
            ("{p[0], q[1], p[2]}, q, c", ["p[0]", "q[1]", "p[2]"]),
            ("{p[0], p[2], p[1]}, q, c", ["p[0]", "p[2]", "p[1]"]),
            ("{d, d, d}, q, c", ["d", "d", "d"]),
        ] {
            let branch = "branch (x1__a, q[0:2]) x1__br;";
            let nets = tied("x1__a", "[0:2]", nets);
            vector_instance(&two, &format!("leaf x1({conn});"), &[branch, uses], &strs(&nets));
        }
        // both terminals tied: the nets of the ports in the order of their declarations
        let mut nets = tied("x1__a", "[0:2]", ["d", "p[0]", "s[5]"]);
        nets.extend(tied("x1__b", "[0:2]", ["q[2]", "c", "d"]));
        let branch = "branch (x1__a, x1__b) x1__br;";
        vector_instance(
            &two,
            "leaf x1({d, p[0], s[5]}, {q[2], c, d}, c);",
            &[branch],
            &strs(&nets),
        );
        // a port that is left open is the bus of the instance, without a tie
        let branch = "branch (x1__a, q[0:2]) x1__br;";
        vector_instance(
            &two,
            "leaf x1(.b(q), .c(c));",
            &[branch, uses],
            &["electrical [0:2] x1__a;"],
        );
        let branch = "branch (p[0:2], x1__b) x1__br;";
        vector_instance(&two, "leaf x1(p);", &[branch, uses], &["electrical [0:2] x1__b;"]);

        // a bus port whose range falls: its leftmost bit is `a[2]`, at the leftmost net
        let down = vector_leaf("[2:0]", items);
        for (conn, branch) in [
            ("p, q, c", "branch (p[0:2], q[0:2]) x1__br;"),
            ("r, q, c", "branch (r[2:0], q[0:2]) x1__br;"),
            ("s[4:2], q, c", "branch (s[4:2], q[0:2]) x1__br;"),
        ] {
            vector_instance(&down, &format!("leaf x1({conn});"), &[branch, uses], &[]);
        }
        let nets = tied("x1__a", "[2:0]", ["s[5]", "p[0]", "d"]);
        let branch = "branch (x1__a, q[0:2]) x1__br;";
        vector_instance(&down, "leaf x1({d, p[0], s[5]}, q, c);", &[branch, uses], &strs(&nets));

        // A bus and a scalar net, on either side, and a bus alone; two names in one
        // declaration. The scalar terminal is the net of its port, as before.
        let items = "branch (a, c) bs, bu;\n    branch (c, a) bt;\n    branch (a) bg;\n    analog \
                     begin\n        I(bs[0]) <+ V(bu[1]);\n        I(bt[1]) <+ V(bg[2]);\n    end";
        let star = vector_leaf("[0:2]", items);
        let uses = ["I(x1__bs[0]) <+ V(x1__bu[1]);", "I(x1__bt[1]) <+ V(x1__bg[2]);"];
        for (conn, a, c, nets) in [
            ("p, q, c", "p[0:2]", "c", vec![]),
            ("r, q, s[4]", "r[2:0]", "s[4]", vec![]),
            ("s[3:1], q", "s[3:1]", "x1__open__c", vec![]),
            ("{d, p[0], s[5]}, q, d", "x1__a", "d", tied("x1__a", "[0:2]", ["d", "p[0]", "s[5]"])),
            (".c(c), .b(q)", "x1__a", "c", vec!["electrical [0:2] x1__a;".to_owned()]),
        ] {
            let branches = [
                format!("branch ({a}, {c}) x1__bs, x1__bu;"),
                format!("branch ({c}, {a}) x1__bt;"),
                format!("branch ({a}) x1__bg;"),
            ];
            let lines: Vec<&str> = branches.iter().map(String::as_str).chain(uses).collect();
            vector_instance(&star, &format!("leaf x1({conn});"), &lines, &strs(&nets));
        }

        // A part of the bus port as a terminal: in place where the nets of that part are a
        // part of one bus, whatever the port is connected to beside them. The bounds are
        // those of the nets. A bit of the port in the body is its net, as before.
        let items =
            "branch (a[1:2], c) bp;\n    analog begin\n        I(bp[0]) <+ V(bp[1]);\n        \
                     I(a[0], c) <+ V(a[0], c);\n    end";
        let part = vector_leaf("[0:2]", items);
        let uses = "I(x1__bp[0]) <+ V(x1__bp[1]);";
        for (conn, branch, bit) in [
            ("p, q, c", "branch (p[1:2], c) x1__bp;", "p[0]"),
            ("r, q, c", "branch (r[1:0], c) x1__bp;", "r[2]"),
            ("s[1:3], q, c", "branch (s[2:3], c) x1__bp;", "s[1]"),
            ("s[3:1], q, c", "branch (s[2:1], c) x1__bp;", "s[3]"),
            ("{d, p[0], p[1]}, q, c", "branch (p[0:1], c) x1__bp;", "d"),
            ("{d, r[2:1]}, q, c", "branch (r[2:1], c) x1__bp;", "d"),
        ] {
            let own = format!("I({bit}, c) <+ V({bit}, c);");
            let lines = [branch, uses, own.as_str()];
            let out = vector_instance(&part, &format!("leaf x1({conn});"), &lines, &[]);
            assert!(!module_of(&out, "top").contains("x1__a"), "{conn}: {out}");
        }
        // tied otherwise: the terminal is that part of the bus of the instance, and so is
        // a bit of the port in the body
        let lines = ["branch (x1__a[1:2], c) x1__bp;", uses, "I(x1__a[0], c) <+ V(x1__a[0], c);"];
        let nets = tied("x1__a", "[0:2]", ["d", "p[0]", "s[5]"]);
        vector_instance(&part, "leaf x1({d, p[0], s[5]}, q, c);", &lines, &strs(&nets));
        vector_instance(&part, "leaf x1(.b(q), .c(c));", &lines, &["electrical [0:2] x1__a;"]);
        // a part that is written against the port, a part of one net, bounds that are
        // constant expressions, and a part of each of two ports
        let items = "branch (a[2:1], c) bq;\n    branch (a[1:1]) b1;\n    branch (a[2-1:1+1], \
                     b[1<<1:1]) bx;\n    analog I(bq[0]) <+ V(b1[0]) + V(bx[1]);";
        let parts = vector_leaf("[0:2]", items);
        let uses = "analog I(x1__bq[0]) <+ V(x1__b1[0]) + V(x1__bx[1]);";
        for (conn, branches) in [
            ("p, q, c", ["(p[2:1], c) x1__bq;", "(p[1:1]) x1__b1;", "(p[1:2], q[2:1]) x1__bx;"]),
            (
                "s[5:3], r, c",
                ["(s[3:4], c) x1__bq;", "(s[4:4]) x1__b1;", "(s[4:3], r[0:1]) x1__bx;"],
            ),
        ] {
            let branches = branches.map(|branch| format!("branch {branch}"));
            let lines: Vec<&str> = branches.iter().map(String::as_str).chain([uses]).collect();
            vector_instance(&parts, &format!("leaf x1({conn});"), &lines, &[]);
        }

        // a range on the name of the branch is kept as it is written
        let items = "branch (a, b) br[5:3], bn [ -1 : 1 ];\n    analog for (i = 0; i < 3; i = i + \
                     1) I(br[5 - i]) <+ V(bn[i - 1]);";
        let named = vector_leaf("[0:2]", items);
        let uses = "I(x1__br[5 - x1__i]) <+ V(x1__bn[x1__i - 1]);";
        let branch = "branch (r[2:0], q[0:2]) x1__br[5:3], x1__bn [ -1 : 1 ];";
        vector_instance(&named, "leaf x1(r, q, c);", &[branch, uses], &[]);
        let branch = "branch (x1__a, q[0:2]) x1__br[5:3], x1__bn [ -1 : 1 ];";
        let nets = tied("x1__a", "[0:2]", ["d", "d", "c"]);
        vector_instance(&named, "leaf x1({d, d, c}, q, c);", &[branch, uses], &strs(&nets));

        // buses of the module of the instance itself are buses of the instance, as before:
        // nothing is tied for them, whatever the ports are connected to
        let items = "electrical [0:2] w, v;\n    branch (w, v) bi;\n    branch (w[0:1], v[2:1]) \
                     bj[7:6];\n    branch (w, a) bm;\n    analog I(bi[0]) <+ V(bj[6]) + V(bm[2]);";
        let inner = vector_leaf("[0:2]", items);
        let lines = [
            "electrical [0:2] x1__w, x1__v;",
            "branch (x1__w, x1__v) x1__bi;",
            "branch (x1__w[0:1], x1__v[2:1]) x1__bj[7:6];",
            "branch (x1__w, s[3:1]) x1__bm;",
            "analog I(x1__bi[0]) <+ V(x1__bj[6]) + V(x1__bm[2]);",
        ];
        vector_instance(&inner, "leaf x1(s[3:1], q, c);", &lines, &[]);

        // a bus port of one net: a bit of a bus is a part of one net of that bus, and a net
        // that is no bit of a bus is tied
        let one = vector_leaf("[5:5]", "branch (a, c) bs;\n    analog I(bs[0]) <+ V(bs[0]);");
        for conn in ["p[1:1], q, c", "p[1], q, c", "{p[1]}, q, c"] {
            let branch = "branch (p[1:1], c) x1__bs;";
            vector_instance(&one, &format!("leaf x1({conn});"), &[branch], &[]);
        }
        let nets = ["electrical [5:5] x1__a;", "analog V(x1__a[5], d) <+ 0;"];
        vector_instance(&one, "leaf x1(d, q, c);", &["branch (x1__a, c) x1__bs;"], &nets);

        // two instances, and the elements of an array of instances: each has its own
        let insts = "leaf x1(p, q, c);\n    leaf x2(r, {d, c, d}, c);";
        let lines = ["branch (p[0:2], q[0:2]) x1__br;", "branch (r[2:0], x2__b) x2__br;"];
        let nets = tied("x2__b", "[0:2]", ["d", "c", "d"]);
        vector_instance(&two, insts, &lines, &strs(&nets));
        let lines = ["branch (s[3:1], q[0:2]) x_0__br;", "branch (s[3:1], q[0:2]) x_m1__br;"];
        vector_instance(&two, "leaf x[-1:0](s[3:1], q, c);", &lines, &[]);
        let lines = ["branch (x_0__a, q[0:2]) x_0__br;", "branch (x_1__a, q[0:2]) x_1__br;"];
        let mut nets = tied("x_0__a", "[0:2]", ["d", "p[0]", "s[5]"]);
        nets.extend(tied("x_1__a", "[0:2]", ["d", "p[0]", "s[5]"]));
        vector_instance(&two, "leaf x[0:1]({d, p[0], s[5]}, q, c);", &lines, &strs(&nets));

        // An instance in an instance: the nets are those that the port of the instance
        // around it is connected to. The module in between is flattened for itself.
        let mid = "module mid(e, f, c);\n    inout [0:2] e, f;\n    inout c;\n    \
                   electrical [0:2] e, f;\n    electrical c;\n    leaf x(f[2:0], e, c);\nendmodule\n";
        let nested = two.clone() + mid;
        let lines = ["branch (q[2:0], r[2:0]) y1__x__br;"];
        let out = vector_instance(&nested, "mid y1(r, q, c);", &lines, &[]);
        assert!(module_of(&out, "mid").contains("branch (f[2:0], e[0:2]) x__br;"), "{out}");
        let lines = ["branch (y1__x__a, r[2:0]) y1__x__br;"];
        let nets = tied("y1__x__a", "[0:2]", ["s[5]", "p[0]", "d"]);
        vector_instance(&nested, "mid y1(r, {d, p[0], s[5]}, c);", &lines, &strs(&nets));

        // another discipline: the tie is written with the access function of its potential
        let heat = "`include \"disciplines.vams\"\nmodule leaf(t, o);\n    inout [0:1] t;\n    \
                    inout o;\n    thermal [0:1] t;\n    electrical o;\n    branch (t) bt;\n    \
                    analog Pwr(bt[0]) <+ Temp(bt[1]);\nendmodule\n";
        let top_heat = |conn: &str| {
            format!(
                "module top(c);\n    inout c;\n    electrical c;\n    thermal [0:1] th;\n    \
                 thermal t1, t2;\n    leaf x1({conn}, c);\n    analog Pwr(t1, t2) <+ Temp(t1, \
                 t2);\nendmodule\n"
            )
        };
        let out = flattened(&(heat.to_owned() + &top_heat("th")));
        assert!(module_of(&out, "top").contains("branch (th[0:1]) x1__bt;"), "{out}");
        assert!(!module_of(&out, "top").contains("x1__t"), "{out}");
        let out = flattened(&(heat.to_owned() + &top_heat("{t1, t2}")));
        let top = module_of(&out, "top");
        assert!(top.contains("branch (x1__t) x1__bt;"), "{out}");
        let all: Vec<&str> = top.lines().filter(|line| !line.trim().is_empty()).collect();
        assert_eq!(
            all[all.len() - 3..],
            [
                "thermal [0:1] x1__t;",
                "analog Temp(x1__t[0], t1) <+ 0;",
                "analog Temp(x1__t[1], t2) <+ 0;"
            ],
            "{out}"
        );

        // escaped names: the branch of the instance has the name of the instance in front
        let escaped = "`include \"disciplines.vams\"\nmodule leaf(\\a+ , c);\n    \
                       inout [0:1] \\a+ ;\n    inout c;\n    electrical [0:1] \\a+ ;\n    \
                       electrical c;\n    branch (\\a+ , c) \\b-r ;\n    \
                       analog I(\\b-r [0]) <+ V(\\b-r [1]);\nendmodule\n";
        let top_escaped = "module top(p, c);\n    inout [0:1] p;\n    inout c;\n    \
                           electrical [0:1] p;\n    electrical c;\n    leaf x1(p, c);\nendmodule\n";
        let out = flattened(&(escaped.to_owned() + top_escaped));
        // (without its white space: an escaped name ends with some)
        let top: String = module_of(&out, "top").split_whitespace().collect();
        for piece in [r"branch(p[0:1],c)\x1__b-r;", r"I(\x1__b-r[0])<+V(\x1__b-r[1]);"] {
            assert!(top.contains(piece), "{piece}: {out}");
        }
    }

    // Stays as it is: a vector branch of a module that no module has an instance of. A
    // module with a vector branch of its own and an instance of a module without one is
    // flattened, and the vector branch is declared as it is written. A file with the
    // module with the vector branch alone has no diagnostic.
    #[test]
    fn a_vector_branch_of_a_module_that_is_no_instance_stays_as_it_is() {
        let plain = vector_leaf("[0:2]", "analog I(a[0], b[0]) <+ V(a[0], b[0]);");
        let out = flattened(&(plain + &vector_top("branch (p, q) br;\n    leaf x1(p, q, c);")));
        assert_eq!(out.matches("branch (p, q) br;").count(), 1, "{out}");

        let items = "branch (a, b) br;\n    analog for (i = 0; i < 3; i = i + 1) I(br[i]) <+ (i + \
                     1)*V(br[i]);";
        let db = CompilationDB::new_virtual(&vector_leaf("[0:2]", items)).unwrap();
        assert_eq!(db.compilation_unit().test_diagnostics(&db), "");
    }

    // A bus port whose discipline has no potential cannot be tied to its nets: the tie is a
    // potential of zero. A module with a vector branch at such a port is the module of an
    // instance where the port is connected to a part of one bus (in place), and is refused
    // at the instantiation where the connection needs the tie: once, and that is the one
    // error.
    #[test]
    fn vector_branch_at_a_bus_port_without_a_potential() {
        let leaf = "`include \"disciplines.vams\"\nmodule leaf(a, c);\n    inout [0:1] a;\n    \
                    inout c;\n    current [0:1] a;\n    electrical c;\n    branch (a) bg;\n    \
                    analog begin\n        I(bg[0]) <+ V(c);\n        I(bg[1]) <+ 2*V(c);\n    \
                    end\nendmodule\n";
        let top = |conn: &str| {
            format!(
                "module top(p, c, d, e);\n    inout [0:1] p;\n    inout c, d, e;\n    \
                 current [0:1] p;\n    current d, e;\n    electrical c;\n    \
                 leaf x1({conn}, c);\nendmodule\n"
            )
        };
        let out = flattened(&(leaf.to_owned() + &top("p[1:0]")));
        assert!(module_of(&out, "top").contains("branch (p[1:0]) x1__bg;"), "{out}");
        assert!(!module_of(&out, "top").contains("x1__a"), "{out}");

        let source = leaf.to_owned() + &top("{d, e}");
        let error = match CompilationDB::new_virtual(&source) {
            Ok(_) => panic!("accepted {source}"),
            Err(error) => error.to_string(),
        };
        // what is refused: the vector branch, its port, and that the port has no potential
        for said in ["vector branch 'bg'", "'leaf'", "port 'a'", "no potential", "'x1'"] {
            assert!(error.contains(said), "{said}: {error}");
        }
        assert!(!error.contains("not supported in an instance"), "{error}");
        // one error, at the instantiation
        assert_eq!(error.matches("error: ").count(), 0, "{error}");
        assert_eq!(error.matches("-->").count(), 1, "{error}");
        assert!(error.contains("--> /root.va:19:5\n"), "{error}");
        assert!(error.contains("19 |     leaf x1({d, e}, c);"), "{error}");
    }

    // A net of the module that has the instance can have any name, also the word that this
    // pass writes for the net of a connection which it has refused (`refused`): it is a net
    // as any other. A bus port without a potential under a vector branch, at such a net and
    // another one, is refused as it is at two nets of other names: once, at the
    // instantiation. (Before, that error was not said for a net of this name, and the
    // flattened text had errors of its own.)
    #[test]
    fn a_net_with_the_name_refused_at_a_bus_port_without_a_potential() {
        // `another` has as many letters as `refused`: the same places in the file
        let exchanged = |text: &str| text.replace("another", "refused");

        let leaf = "`include \"disciplines.vams\"\nmodule leaf(a, c);\n    inout [0:1] a;\n    \
                    inout c;\n    current [0:1] a;\n    electrical c;\n    branch (a) bg;\n    \
                    analog begin\n        I(bg[0]) <+ V(c);\n        I(bg[1]) <+ 2*V(c);\n    \
                    end\nendmodule\n";
        let top = |net: &str| {
            format!(
                "module top(p, c, e, {net});\n    inout [0:1] p;\n    inout c, e, {net};\n    \
                 current [0:1] p;\n    current e, {net};\n    electrical c;\n    \
                 leaf x1({{{net}, e}}, c);\nendmodule\n"
            )
        };
        let refused = |source: String| match CompilationDB::new_virtual(&source) {
            Ok(_) => panic!("accepted {source}"),
            Err(error) => error.to_string(),
        };
        let error = refused(leaf.to_owned() + &top("refused"));
        assert_eq!(error, exchanged(&refused(leaf.to_owned() + &top("another"))));
        for said in ["vector branch 'bg'", "'leaf'", "port 'a'", "no potential", "'x1'"] {
            assert!(error.contains(said), "{said}: {error}");
        }
        // one error, at the instantiation
        assert_eq!(error.matches("error: ").count(), 0, "{error}");
        assert_eq!(error.matches("-->").count(), 1, "{error}");
        assert!(error.contains("--> /root.va:19:5\n"), "{error}");
        assert!(error.contains("19 |     leaf x1({refused, e}, c);"), "{error}");
    }

    // The same name where the port has a potential: a port that is tied to a net of the
    // name `refused`, one that is in place at a bus of that name and one that is left open
    // beside it are written as they are with another name.
    #[test]
    fn a_net_with_the_name_refused_is_a_net_as_any_other() {
        let exchanged = |text: &str| text.replace("another", "refused");

        // `top` with the buses `p` and `q`, the net `c`, and `net`: a net, or a bus of the
        // range `range`
        let items = "branch (a, b) br;\n    branch (a, c) bs;\n    analog I(br[0]) <+ V(bs[1]);";
        let two = vector_leaf("[0:2]", items);
        let top = |net: &str, range: &str, conn: &str| {
            format!(
                "module top(p, q, c, {net});\n    inout [0:2] p, q;\n    inout c;\n    \
                 inout {range}{net};\n    electrical [0:2] p, q;\n    electrical c;\n    \
                 electrical {range}{net};\n    leaf x1({conn});\n    analog I(c) <+ V(c);\n\
                 endmodule\n"
            )
        };
        let bus = "electrical [0:2] x1__a;";
        for (range, conn, lines, has_bus) in [
            // tied: beside another net, and at every bit
            (
                "",
                "{another, p[0], another}, q, c",
                vec![
                    "branch (x1__a, q[0:2]) x1__br;",
                    "branch (x1__a, c) x1__bs;",
                    bus,
                    "analog V(x1__a[0], refused) <+ 0;",
                    "analog V(x1__a[1], p[0]) <+ 0;",
                    "analog V(x1__a[2], refused) <+ 0;",
                ],
                true,
            ),
            (
                "",
                "{another, another, another}, q, another",
                vec![
                    "branch (x1__a, refused) x1__bs;",
                    bus,
                    "analog V(x1__a[0], refused) <+ 0;",
                    "analog V(x1__a[1], refused) <+ 0;",
                    "analog V(x1__a[2], refused) <+ 0;",
                ],
                true,
            ),
            // in place: a bus of that name, and a part of it against its range
            ("[0:2] ", "another, q, c", vec!["branch (refused[0:2], q[0:2]) x1__br;"], false),
            ("[0:2] ", "q, another[2:0], c", vec!["branch (q[0:2], refused[2:0]) x1__br;"], false),
            // left open, beside a bus and beside a net of that name
            (
                "[0:2] ",
                ".b(another), .c(c)",
                vec!["branch (x1__a, refused[0:2]) x1__br;", bus],
                true,
            ),
            ("", ".b(q), .c(another)", vec!["branch (x1__a, refused) x1__bs;", bus], true),
        ] {
            let out = flattened(&(two.clone() + &top("refused", range, &exchanged(conn))));
            let other = flattened(&(two.clone() + &top("another", range, conn)));
            assert_eq!(out, exchanged(&other), "{conn}");
            let text = module_of(&out, "top");
            for line in &lines {
                assert_eq!(text.matches(line).count(), 1, "{conn}: {line}: {text}");
            }
            assert_eq!(text.contains("x1__a"), has_bus, "{conn}: {text}");
            // no tie but those
            let ties = lines.iter().filter(|line| line.ends_with(" <+ 0;")).count();
            assert_eq!(text.matches(" <+ 0;").count(), ties, "{conn}: {text}");
        }
    }

    // The name of a vector branch is a name of its module, as that of a bus is: the module
    // declares the elements `br[0]` and `br[1]`, and `br` itself is in no scope. A port
    // that is connected to it is refused at the connection, as one that is connected to a
    // branch between two nets is. (It was taken for a net that the module does not declare:
    // a warning said so, the declaration of that net was written into the flattened text,
    // and the error was one of that text.) An item of an instance that gets the name of a
    // vector branch where the instances are flattened is refused at the instantiation.
    #[test]
    fn the_name_of_a_vector_branch_is_a_name_of_its_module() {
        let source = |items: &str| {
            format!(
                "`include \"disciplines.vams\"\nmodule leaf(p, n);\n    inout p, n;\n    \
                 electrical p, n;\n    electrical mid;\n    analog begin\n        I(p, mid) <+ \
                 V(p, mid);\n        I(mid, n) <+ V(mid, n);\n    end\nendmodule\nmodule \
                 top(a, b, c);\n    inout [0:1] a, b;\n    inout c;\n    electrical [0:1] a, \
                 b;\n    electrical c;\n    {items}\nendmodule\n"
            )
        };
        let refused = |items: &str| match CompilationDB::new_virtual(&source(items)) {
            Ok(db) => panic!("accepted {items}: {}", db.compilation_unit().test_diagnostics(&db)),
            Err(error) => error.to_string(),
        };
        let use_of = "analog I(br[0]) <+ V(br[0]);";
        // the connection is in line 17: what is connected, the message, and where it is
        // underlined
        for (conn, message, column, width) in [
            ("leaf x1(br, c);", "'br' is a vector branch of module 'top', not a net", 13, 2),
            ("leaf x1(c, br);", "'br' is a vector branch of module 'top', not a net", 16, 2),
            ("leaf x1(br[1], c);", "'br[1]' does not name a bit of a bus", 13, 5),
        ] {
            let error = refused(&format!("branch (a, b) br;\n    {conn}\n    {use_of}"));
            // once, at the connection in the file as it was written
            let place = format!("   --> /root.va:17:{column}\n   |\n17 |     {conn}\n   | ");
            let underlined = " ".repeat(column - 1) + &"^".repeat(width);
            assert_eq!(error, format!("{message}\n{place}{underlined}"), "{conn}");
        }

        // the net `mid` of the instance `x1` is `x1__mid` where the instance is flattened
        let error = refused(
            "branch (a, b) x1__mid;\n    leaf x1(a[0], c);\n    analog I(x1__mid[0]) <+ \
             V(x1__mid[0]);",
        );
        let message = "net 'mid' of instance 'x1' (module 'leaf') and vector branch 'x1__mid' \
                       of module 'top' both have the name 'x1__mid' where the instances are \
                       flattened: rename the instance or that item of the module";
        assert!(error.starts_with(message), "{error}");
        assert_eq!(error.matches("-->").count(), 1, "{error}");
        assert!(error.contains("--> /root.va:17:"), "{error}");
    }

    // An element of a vector branch of an instance by a path, `V(x1.br[1])`
    // ("hierarchical_branch_identifier [ constant_expression ]", Verilog-AMS 2023, A.8.9).
    // The path is the name that the branch has where the instance is flattened, as the path
    // to a branch between two nets of an instance is, and its index stays what it is: an
    // integer, a constant expression, a genvar of a loop of the module that has the path.
    // It is read, and it is the destination of a contribution: "Potential and flow
    // contributions to named and unnamed branches can be done hierarchically." (6.7.1)
    // (Before, the module of the instance was refused for its vector branch.)
    #[test]
    fn an_element_of_a_vector_branch_of_an_instance_by_a_path() {
        let source = "`include \"disciplines.vams\"\nmodule leaf(a, b);\n    inout [0:1] a, b;\n    \
                      electrical [0:1] a, b;\n    branch (a, b) br;\n    branch (a, b) bn[5:4];\n    \
                      analog begin\n        I(br[0]) <+ 1m*V(br[0]);\n        I(br[1]) <+ \
                      2m*V(br[1]);\n        I(bn[5]) <+ 3m*V(bn[4]);\n    end\nendmodule\nmodule \
                      mid(a, b);\n    inout [0:1] a, b;\n    electrical [0:1] a, b;\n    leaf x(a, \
                      b);\n    analog I(a[0], b[0]) <+ 1u*V(x.br[1]) + 1u*V(mid.x.bn[4]);\n\
                      endmodule\nmodule top(a, b);\n    inout [0:1] a, b;\n    electrical [0:1] a, \
                      b;\n    genvar k;\n    analog I(a[0], b[1]) <+ 1u*V(x1.br[1]) + 2u*I(x1 . br \
                      [ 0 ]) + 3u*V(top.x1.br[0]) + 4u*V($root.top.x1.bn[5]);\n    leaf x1(a, b);\n    \
                      leaf x[0:1](b, a);\n    mid y1(a, b);\n    analog begin\n        for (k = 0; k \
                      < 2; k = k + 1)\n            I(a[0], b[1]) <+ 1u*V(x1.br[k]) + 1u*V(x1.bn[5 - \
                      k]);\n        I(x1.br[1]) <+ 1u*V(x1.br[2-1]);\n        I(x[0].br[0]) <+ \
                      1u*V(x[1].br[1]);\n        I(y1.x.br[0]) <+ 1u*V(top.y1.x.bn[4]);\n    \
                      end\nendmodule\n";
        let out = flattened(source);
        let top = module_of(&out, "top");
        for text in [
            // the path is written in front of the instantiation, with white space in it,
            // and behind the name of the module
            "analog I(a[0], b[1]) <+ 1u*V(x1__br[1]) + 2u*I(x1__br [ 0 ]) + 3u*V(top.x1__br[0]) + \
             4u*V($root.top.x1__bn[5]);",
            // a genvar of the module that has the path, a range on the name of the branch
            "I(a[0], b[1]) <+ 1u*V(x1__br[k]) + 1u*V(x1__bn[5 - k]);",
            // the destination of a contribution, and a constant expression
            "I(x1__br[1]) <+ 1u*V(x1__br[2-1]);",
            // the elements of an array of instances, and an instance of an instance
            "I(x_0__br[0]) <+ 1u*V(x_1__br[1]);",
            "I(y1__x__br[0]) <+ 1u*V(top.y1__x__bn[4]);",
            // the paths of the module of an instance
            "analog I(a[0], b[0]) <+ 1u*V(y1__x__br[1]) + 1u*V(top.y1__x__bn[4]);",
            // the branches that the paths lead to
            "branch (a[0:1], b[0:1]) x1__br;",
            "branch (a[0:1], b[0:1]) x1__bn[5:4];",
            "branch (b[0:1], a[0:1]) x_0__br;",
            "branch (b[0:1], a[0:1]) x_1__br;",
            "branch (a[0:1], b[0:1]) y1__x__br;",
        ] {
            assert_eq!(top.matches(text).count(), 1, "{text}: {top}");
        }
        // every module of the file is flattened for itself
        let mid = module_of(&out, "mid");
        let text = "analog I(a[0], b[0]) <+ 1u*V(x__br[1]) + 1u*V(mid.x__bn[4]);";
        assert_eq!(mid.matches(text).count(), 1, "{text}: {mid}");
        assert!(!out.contains(MARK), "{out}");
    }

    // An element of the branch of a bus port of an instance by a path, `I(x1.po[1])`:
    // "Potential and flow access for named and unnamed branches (including port branches)
    // can be done hierarchically." (Verilog-AMS 2023, 6.7.1) It is the flow of the branch
    // that leads into the bit of that element, as `I(x1.pb)` is for the branch of a port
    // that is one net. The index is an integer, as that of a bit of a bus port of an
    // instance by a path is (`x1.d[0]`). (Before, the module of the instance was refused
    // for its vector branch, and a second line said of a port that is connected that it
    // is left open.)
    #[test]
    fn an_element_of_the_branch_of_a_bus_port_of_an_instance_by_a_path() {
        // `po[0]` is the flow into `o[3]`, the leftmost bit of the port, `po[2]` that into
        // `o[1]`; the module reads both itself
        let leaf = "`include \"disciplines.vams\"\nmodule leaf(o, c);\n    inout [3:1] o;\n    \
                    inout c;\n    electrical [3:1] o;\n    electrical c;\n    branch (<o>) po;\n    \
                    analog begin\n        I(o[3], o[2]) <+ 1m*V(o[3], o[2]);\n        I(o[2], \
                    o[1]) <+ 1m*V(o[2], o[1]);\n        I(c) <+ 2.0*I(po[0]) + 3.0*I(po[2]);\n    \
                    end\nendmodule\n";
        let top = |conn: &str, stmts: &str| {
            format!(
                "module top(a, c);\n    inout [0:2] a;\n    inout c;\n    electrical [0:2] a;\n    \
                 electrical c;\n    genvar k;\n    leaf x1({conn});\n    analog begin\n        \
                 {stmts}\n    end\nendmodule\n"
            )
        };
        let refused = |source: String| match CompilationDB::new_virtual(&source) {
            Ok(_) => panic!("accepted {source}"),
            Err(error) => error.to_string(),
        };

        // with white space in the path, and behind the name of the module
        let stmts = "I(c) <+ 5.0*I(x1.po[0]) + 7.0*I(x1 . po [ 2 ]) + I(top.x1.po[0]);";
        let out = flattened(&(leaf.to_owned() + &top("a, c", stmts)));
        let top_text = module_of(&out, "top");
        for text in [
            "I(c) <+ 2.0*I(x1__flow__o__3) + 3.0*I(x1__flow__o__1);",
            "I(c) <+ 5.0*I(x1__flow__o__3) + 7.0*I(x1__flow__o__1) + I(top.x1__flow__o__3);",
        ] {
            assert_eq!(top_text.matches(text).count(), 1, "{text}: {top_text}");
        }
        let all: Vec<&str> = top_text.lines().filter(|line| !line.trim().is_empty()).collect();
        assert_eq!(
            all[all.len() - 6..],
            [
                "electrical [3:1] x1__o;",
                "branch (a[2], x1__o[1]) x1__flow__o__1;",
                "analog V(x1__flow__o__1) <+ 0;",
                "analog V(x1__o[2], a[1]) <+ 0;",
                "branch (a[0], x1__o[3]) x1__flow__o__3;",
                "analog V(x1__flow__o__3) <+ 0;"
            ],
            "{out}"
        );
        assert!(!top_text.contains("x1__po") && !top_text.contains("branch (<"), "{out}");
        assert!(!out.contains(MARK), "{out}");

        // An index that is no integer: one error, which names the path and asks for an
        // integer. It does not say that the port is left open, which it is not.
        for stmts in
            ["I(c) <+ I(x1.po[1 - 1]);", "for (k = 0; k < 3; k = k + 1) I(c) <+ I(x1.po[k]);"]
        {
            let error = refused(leaf.to_owned() + &top("a, c", stmts));
            assert!(error.starts_with("path 'x1.po': 'po' is "), "{stmts}: {error}");
            assert!(error.contains("an integer selects ('x1.po[0]')"), "{stmts}: {error}");
            assert!(!error.contains("left open"), "{stmts}: {error}");
            assert_eq!(error.matches("error: ").count(), 0, "{stmts}: {error}");
        }

        // a port that the instance leaves open: no flow enters there, as for the branch of
        // a port that is one net
        assert_eq!(
            refused(leaf.to_owned() + &top(".c(c)", "I(c) <+ I(x1.po[0]);")),
            "path 'x1.po': 'po' is a branch of the port 'o' of an instance, and that port is \
             left open: no flow enters there, and a path to such a branch is not supported"
        );
    }

    /// `leaf(o, c)` with the bus port `o` (`[3:1]`) and the branch `branch` of that port,
    /// a chain of three conductances from `o[3]` to `c`, and `reads`
    fn port_branch_leaf(branch: &str, reads: &str) -> String {
        format!(
            "`include \"disciplines.vams\"\nmodule leaf(o, c);\n    inout [3:1] o;\n    \
             inout c;\n    electrical [3:1] o;\n    electrical c;\n    branch (<o>) {branch};\n    \
             analog begin\n        I(o[3], o[2]) <+ 1m*V(o[3], o[2]);\n        I(o[2], o[1]) <+ \
             1m*V(o[2], o[1]);\n        I(o[1], c) <+ 1m*V(o[1], c);\n        {reads}\n    end\n\
             endmodule\n"
        )
    }

    /// `top` with the buses `a` (`[0:2]`), `r` (`[2:0]`) and `s` (`[0:5]`), the nets `c` and
    /// `d`, and `items`
    fn port_branch_top(items: &str) -> String {
        format!(
            "module top(a, r, s, c, d);\n    inout [0:2] a;\n    inout [2:0] r;\n    \
             inout [0:5] s;\n    inout c, d;\n    electrical [0:2] a;\n    electrical [2:0] r;\n    \
             electrical [0:5] s;\n    electrical c, d;\n    {items}\nendmodule\n"
        )
    }

    /// The last `count` lines of the module `name` of a flattened file, without its empty
    /// lines: the nets of the ports that are nets of an instance, and their ties
    fn last_lines<'a>(out: &'a str, name: &str, count: usize) -> Vec<&'a str> {
        let all: Vec<&str> =
            module_of(out, name).lines().filter(|line| !line.trim().is_empty()).collect();
        all[all.len() - count..].to_vec()
    }

    // An element of the branch of a bus port of an instance that a path reads and the
    // module of the instance does not: `I(x1.po[1])`, where `leaf` declares `branch (<o>)
    // po;` and reads no element, or other ones. The path counts as a read of that element:
    // its bit of the port is behind a branch as it is where the module of the instance
    // reads `I(po[1])` itself, and the path is the flow of that branch. The branch of a
    // port that is one net is read so already, since its declaration puts the port behind
    // a branch. Nothing else gets a branch: not a bit that neither the module nor a path
    // reads, and not the port of another instance of the module. (Before, such a path was
    // refused: "the module of that instance does not read its flow".)
    #[test]
    fn an_element_of_the_branch_of_a_bus_port_that_only_a_path_reads() {
        // `po[0]` is the flow into `o[3]`, the leftmost bit of the port, `po[1]` that into
        // `o[2]`, and `po[2]` that into `o[1]`
        let quiet = port_branch_leaf("po", "");
        let body = [
            "I(x1__o[3], x1__o[2]) <+ 1m*V(x1__o[3], x1__o[2]);",
            "I(x1__o[2], x1__o[1]) <+ 1m*V(x1__o[2], x1__o[1]);",
            "I(x1__o[1], c) <+ 1m*V(x1__o[1], c);",
        ];
        // what is written for the port, with the nets of `o[3]`, `o[2]` and `o[1]`: the
        // bus of the instance, the branch into the bit 2, and the ties of the other bits
        let middle = |x: &str, [n3, n2, n1]: [&str; 3]| {
            vec![
                format!("electrical [3:1] {x}__o;"),
                format!("analog V({x}__o[1], {n1}) <+ 0;"),
                format!("branch ({n2}, {x}__o[2]) {x}__flow__o__2;"),
                format!("analog V({x}__flow__o__2) <+ 0;"),
                format!("analog V({x}__o[3], {n3}) <+ 0;"),
            ]
        };
        // the port at a bus, at a bus that runs the other way, at a part, at a part against
        // its bus, at a concatenation of other nets, at bits of two buses, at one net
        for (conn, nets) in [
            ("a", ["a[0]", "a[1]", "a[2]"]),
            ("r", ["r[2]", "r[1]", "r[0]"]),
            ("s[1:3]", ["s[1]", "s[2]", "s[3]"]),
            ("s[3:1]", ["s[3]", "s[2]", "s[1]"]),
            ("{d, a[0], s[5]}", ["d", "a[0]", "s[5]"]),
            ("{a[0], r[1], a[2]}", ["a[0]", "r[1]", "a[2]"]),
            ("{d, d, d}", ["d", "d", "d"]),
        ] {
            let items = format!("leaf x1({conn}, c);\n    analog I(d) <+ 5.0*I(x1.po[1]);");
            let out = flattened(&(quiet.clone() + &port_branch_top(&items)));
            let text = module_of(&out, "top");
            for line in body.into_iter().chain(["analog I(d) <+ 5.0*I(x1__flow__o__2);"]) {
                assert_eq!(text.matches(line).count(), 1, "{conn}: {line}: {text}");
            }
            assert_eq!(last_lines(&out, "top", 5), strs(&middle("x1", nets)), "{conn}: {out}");
            assert!(!text.contains("x1__po") && !text.contains("branch (<"), "{conn}: {out}");
            assert!(!out.contains(MARK), "{conn}: {out}");
            assert_eq!(module_of(&out, "leaf"), module_of(&quiet, "leaf"), "{conn}");
        }

        // the path in front of the instantiation, with white space in it, and behind the
        // name of the module
        let items = "analog I(d) <+ I(x1 . po [ 1 ]) + 2.0*I(top.x1.po[1]);\n    leaf x1(a, c);";
        let out = flattened(&(quiet.clone() + &port_branch_top(items)));
        let line = "analog I(d) <+ I(x1__flow__o__2) + 2.0*I(top.x1__flow__o__2);";
        assert_eq!(module_of(&out, "top").matches(line).count(), 1, "{out}");
        let nets = middle("x1", ["a[0]", "a[1]", "a[2]"]);
        assert_eq!(last_lines(&out, "top", 5), strs(&nets), "{out}");

        // The module reads the element 0 itself and a path reads the element 2, and the
        // element 0 as well: the bits 3 and 1 are behind a branch, each once.
        let own = port_branch_leaf("po", "I(c) <+ 2.0*I(po[0]);");
        let items = "leaf x1(a, c);\n    analog I(d) <+ 5.0*I(x1.po[2]) + 7.0*I(x1.po[0]);";
        let out = flattened(&(own + &port_branch_top(items)));
        let text = module_of(&out, "top");
        for line in [
            "I(c) <+ 2.0*I(x1__flow__o__3);",
            "analog I(d) <+ 5.0*I(x1__flow__o__1) + 7.0*I(x1__flow__o__3);",
        ] {
            assert_eq!(text.matches(line).count(), 1, "{line}: {text}");
        }
        assert_eq!(
            last_lines(&out, "top", 6),
            [
                "electrical [3:1] x1__o;",
                "branch (a[2], x1__o[1]) x1__flow__o__1;",
                "analog V(x1__flow__o__1) <+ 0;",
                "analog V(x1__o[2], a[1]) <+ 0;",
                "branch (a[0], x1__o[3]) x1__flow__o__3;",
                "analog V(x1__flow__o__3) <+ 0;"
            ],
            "{out}"
        );

        // Two instances and an array of two: the path leads into one of them, and only
        // that one has its bit behind a branch. The others are their nets, as before.
        let items = "leaf x1(a, c);\n    leaf x2(r, c);\n    leaf x[0:1](s[1:3], c);\n    \
                     analog I(d) <+ I(x2.po[0]) + I(x[1].po[2]);";
        let out = flattened(&(quiet.clone() + &port_branch_top(items)));
        let text = module_of(&out, "top");
        let line = "analog I(d) <+ I(x2__flow__o__3) + I(x_1__flow__o__1);";
        assert_eq!(text.matches(line).count(), 1, "{text}");
        assert_eq!(
            last_lines(&out, "top", 10),
            [
                "electrical [3:1] x2__o;",
                "analog V(x2__o[1], r[0]) <+ 0;",
                "analog V(x2__o[2], r[1]) <+ 0;",
                "branch (r[2], x2__o[3]) x2__flow__o__3;",
                "analog V(x2__flow__o__3) <+ 0;",
                "electrical [3:1] x_1__o;",
                "branch (s[3], x_1__o[1]) x_1__flow__o__1;",
                "analog V(x_1__flow__o__1) <+ 0;",
                "analog V(x_1__o[2], s[2]) <+ 0;",
                "analog V(x_1__o[3], s[1]) <+ 0;"
            ],
            "{out}"
        );
        assert!(!text.contains("x1__o") && !text.contains("x_0__o"), "{out}");
        assert_eq!(text.matches("I(a[0], a[1]) <+ 1m*V(a[0], a[1]);").count(), 1, "{text}");
        assert_eq!(text.matches("I(s[1], s[2]) <+ 1m*V(s[1], s[2]);").count(), 1, "{text}");

        // An instance in an instance. The module in between reads the element 0 by a path,
        // and the module around it the element 2: in that one both bits are behind a
        // branch. The module in between, flattened for itself, has its own read only.
        let mid = |stmt: &str| {
            format!(
                "module mid(f, c);\n    inout [0:2] f;\n    inout c;\n    electrical [0:2] f;\n    \
                 electrical c;\n    leaf x1(f[2:0], c);\n    {stmt}\nendmodule\n"
            )
        };
        let items = "mid y1(a, c);\n    analog I(d) <+ 5.0*I(y1.x1.po[2]) + I(top.y1.x1.po[2]);";
        let nested = quiet.clone() + &mid("analog I(c) <+ 2.0*I(x1.po[0]);");
        let out = flattened(&(nested + &port_branch_top(items)));
        let text = module_of(&out, "top");
        for line in [
            "analog I(c) <+ 2.0*I(y1__x1__flow__o__3);",
            "analog I(d) <+ 5.0*I(y1__x1__flow__o__1) + I(top.y1__x1__flow__o__1);",
        ] {
            assert_eq!(text.matches(line).count(), 1, "{line}: {text}");
        }
        assert_eq!(
            last_lines(&out, "top", 6),
            [
                "electrical [3:1] y1__x1__o;",
                "branch (a[0], y1__x1__o[1]) y1__x1__flow__o__1;",
                "analog V(y1__x1__flow__o__1) <+ 0;",
                "analog V(y1__x1__o[2], a[1]) <+ 0;",
                "branch (a[2], y1__x1__o[3]) y1__x1__flow__o__3;",
                "analog V(y1__x1__flow__o__3) <+ 0;"
            ],
            "{out}"
        );
        let text = module_of(&out, "mid");
        assert_eq!(text.matches("analog I(c) <+ 2.0*I(x1__flow__o__3);").count(), 1, "{text}");
        assert_eq!(
            last_lines(&out, "mid", 5),
            [
                "electrical [3:1] x1__o;",
                "analog V(x1__o[1], f[0]) <+ 0;",
                "analog V(x1__o[2], f[1]) <+ 0;",
                "branch (f[2], x1__o[3]) x1__flow__o__3;",
                "analog V(x1__flow__o__3) <+ 0;"
            ],
            "{out}"
        );
        // only the module around it reads: the module in between has no bit behind a branch
        let items = "mid y1(a, c);\n    analog I(d) <+ 5.0*I(y1.x1.po[1]);";
        let nested = quiet.clone() + &mid("analog I(c) <+ V(c);");
        let out = flattened(&(nested + &port_branch_top(items)));
        let line = "analog I(d) <+ 5.0*I(y1__x1__flow__o__2);";
        assert_eq!(module_of(&out, "top").matches(line).count(), 1, "{out}");
        let nets = middle("y1__x1", ["a[2]", "a[1]", "a[0]"]);
        assert_eq!(last_lines(&out, "top", 5), strs(&nets), "{out}");
        assert!(!module_of(&out, "mid").contains("x1__o"), "{out}");

        // a range on the name of the branch: `po[7]` is the flow into `o[1]`, and with the
        // range `[-1:1]`, `po[-1]` is that into `o[3]`
        for (branch, path, bit, nets) in [
            ("po[5:7]", "x1.po[7]", 1, ["branch (a[2], x1__o[1]) x1__flow__o__1;", "a[1]", "a[0]"]),
            (
                "po [ -1 : 1 ]",
                "x1.po[-1]",
                3,
                ["branch (a[0], x1__o[3]) x1__flow__o__3;", "a[1]", "a[2]"],
            ),
        ] {
            let items = format!("leaf x1(a, c);\n    analog I(d) <+ 5.0*I({path});");
            let out = flattened(&(port_branch_leaf(branch, "") + &port_branch_top(&items)));
            let text = module_of(&out, "top");
            let line = format!("analog I(d) <+ 5.0*I(x1__flow__o__{bit});");
            assert_eq!(text.matches(&line).count(), 1, "{path}: {text}");
            let [tie, middle_net, other] = nets;
            let other_bit = 4 - bit;
            for line in [
                tie.to_owned(),
                format!("analog V(x1__flow__o__{bit}) <+ 0;"),
                format!("analog V(x1__o[2], {middle_net}) <+ 0;"),
                format!("analog V(x1__o[{other_bit}], {other}) <+ 0;"),
            ] {
                assert_eq!(text.matches(&line).count(), 1, "{path}: {line}: {text}");
            }
            assert_eq!(text.matches("branch (").count(), 1, "{path}: {text}");
        }
    }

    // What stays of a path to an element of the branch of a bus port of an instance, where
    // the module of the instance does not read that element. Without the path nothing is
    // written for the port: the declaration of the branch alone puts no bit behind a
    // branch. A port that the instance leaves open has the message of the branch of a port
    // that is one net, and an index that is no integer has its message.
    #[test]
    fn what_stays_of_a_path_to_an_element_that_its_module_does_not_read() {
        let quiet = port_branch_leaf("po", "");
        let out = flattened(&(quiet.clone() + &port_branch_top("leaf x1(a, c);")));
        let text = module_of(&out, "top");
        assert!(!text.contains("x1__o") && !text.contains("branch"), "{out}");
        assert_eq!(text.matches("I(a[0], a[1]) <+ 1m*V(a[0], a[1]);").count(), 1, "{text}");

        let refused = |items: &str| {
            let source = quiet.clone() + &port_branch_top(items);
            match CompilationDB::new_virtual(&source) {
                Ok(_) => panic!("accepted {source}"),
                Err(error) => error.to_string(),
            }
        };
        assert_eq!(
            refused("leaf x1(.c(c));\n    analog I(d) <+ 5.0*I(x1.po[1]);"),
            "path 'x1.po': 'po' is a branch of the port 'o' of an instance, and that port is \
             left open: no flow enters there, and a path to such a branch is not supported"
        );
        let error = refused("leaf x1(a, c);\n    analog I(d) <+ 5.0*I(x1.po[2 - 1]);");
        assert!(error.starts_with("path 'x1.po': 'po' is "), "{error}");
        assert!(error.contains("an integer selects ('x1.po[0]')"), "{error}");
        assert_eq!(error.matches("error: ").count(), 0, "{error}");
    }

    // Stays as it is: a branch between two nets of an instance, which the vector branch of
    // an instance follows in its names and in its paths. Its declaration with the nets of
    // the instance, and the path to it, read and as the destination of a contribution, in
    // an element of an array of instances and in an instance of an instance. The whole
    // text of the module is held, without its empty lines.
    #[test]
    fn a_branch_between_two_nets_of_an_instance_stays_as_it_is() {
        let source = "`include \"disciplines.vams\"\nmodule leaf(p, n);\n    inout p, n;\n    \
                      electrical p, n, mid;\n    branch (p, mid) br;\n    analog begin\n        \
                      I(br) <+ 1m*V(br);\n        I(mid, n) <+ 2m*V(mid, n);\n    end\nendmodule\n\
                      module mid(p, n);\n    inout p, n;\n    electrical p, n;\n    leaf x(p, n);\n\
                      endmodule\nmodule top(a, b);\n    inout a, b;\n    electrical a, b;\n    \
                      leaf x1(a, b);\n    leaf x[0:1](b, a);\n    mid y1(a, b);\n    analog \
                      begin\n        I(a, b) <+ 1u*V(x1.br) + 2u*I(x1.br);\n        I(x1.br) <+ \
                      3u*V(x[0].br);\n        I(x[1].br) <+ 4u*V(y1.x.br);\n        I(y1.x.br) <+ \
                      5u*V(top.x1.br);\n    end\nendmodule\n";
        let out = flattened(source);
        let top = module_of(&out, "top");
        let lines: Vec<&str> = top.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        // what an instance of `leaf` between `p` and `n` is, under the names `x`
        let instance = |x: &str, p: &str, n: &str| {
            [
                format!("electrical {x}__mid;"),
                format!("branch ({p}, {x}__mid) {x}__br;"),
                "analog begin".to_owned(),
                format!("I({x}__br) <+ 1m*V({x}__br);"),
                format!("I({x}__mid, {n}) <+ 2m*V({x}__mid, {n});"),
                "end".to_owned(),
            ]
        };
        let mut expected = vec!["module top(a, b);".to_owned(), "inout a, b;".to_owned()];
        expected.push("electrical a, b;".to_owned());
        expected.extend(instance("x1", "a", "b"));
        expected.extend(instance("x_0", "b", "a"));
        expected.extend(instance("x_1", "b", "a"));
        expected.extend(instance("y1__x", "a", "b"));
        expected.extend(
            [
                "analog begin",
                "I(a, b) <+ 1u*V(x1__br) + 2u*I(x1__br);",
                "I(x1__br) <+ 3u*V(x_0__br);",
                "I(x_1__br) <+ 4u*V(y1__x__br);",
                "I(y1__x__br) <+ 5u*V(top.x1__br);",
                "end",
            ]
            .map(str::to_owned),
        );
        assert_eq!(lines, expected, "{top}");
        // the modules without an instance are the text that was written
        assert_eq!(module_of(&out, "leaf"), module_of(source, "leaf"));
    }
}
