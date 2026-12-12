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
//! Known limitation: diagnostics for code that originated inside an
//! inlined instance point at the synthesized flattened file, not the
//! original module's source location (no cross-file span provenance is
//! tracked, unlike the `` `include``/macro-expansion machinery in
//! `preprocessor::sourcemap`, which this pass deliberately does not hook
//! into -- see `Enhancement-5.md` for the rationale).
//!
//! Bus port actuals may be whole buses or constant part-selects. Bindings
//! are built in declaration order, retaining the direction of both ranges.
//! Explicit slices are width/bounds checked rather than broadcast as text.
//! Scalar instance-array ports retain the matching-width bus heuristic.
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

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use basedb::diagnostics::{DiagnosticSink, Report, Severity};
use basedb::{AstId, AstIdMap, BaseDB, VfsStorage};
use hir_def::db::HirDefDB;
use hir_def::item_tree::{bus_bit_name, BusDecl, ItemTree, Module as TreeModule, ModuleItem, Node};
use hir_def::ItemTreeId;
use syntax::name::{AsName, Name};
use syntax::{ast, AstNode, ConstExprValue, Parse, SourceFile, TextRange, TextSize};
use tokens::lexer::{LiteralKind, TokenKind};

use crate::db::CompilationDB;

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

    let mut ctx = ElabCtx {
        tree: &tree,
        ast_id_map: &ast_id_map,
        parse: &parse,
        by_name,
        errors: Vec::new(),
        transition_times,
        top: None,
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
        anyhow::bail!("{}", ctx.errors.join("\n"));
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
    let file_id = db.vfs().write().add_virt_file(&synth_name, out.into());

    let include_dirs = db.include_dirs(root_file);
    db.set_include_dirs(file_id, include_dirs);
    let macro_flags = db.macro_flags(root_file);
    db.set_macro_flags(file_id, macro_flags);
    let overwrites = db.global_lint_overwrites(root_file);
    db.set_global_lint_overwrites(file_id, overwrites);

    db.set_root_file(file_id);
    Ok(())
}

struct ElabCtx<'a> {
    tree: &'a ItemTree,
    ast_id_map: &'a AstIdMap,
    parse: &'a Parse<SourceFile>,
    by_name: HashMap<Name, ItemTreeId<TreeModule>>,
    errors: Vec<String>,
    /// The time of the `default_transition that each module of the file follows, `None`
    /// where the simulator decides (no directive, or a time of zero)
    transition_times: HashMap<ItemTreeId<TreeModule>, Option<f64>>,
    /// The module of the file that is being flattened
    top: Option<ItemTreeId<TreeModule>>,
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
    /// no map.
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
                    return Some(ByIndex::Up { base: base.to_owned(), offset: up });
                }
                if of_bus.iter().all(|(bit, _, actual)| actual + bit == down) {
                    return Some(ByIndex::Down { base: base.to_owned(), offset: down });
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
}

/// Reads `base[bit]`, the net of a bit of a bus as `bind_port` writes it
fn bus_bit(net: &str) -> Option<(&str, i64)> {
    let mut tokens = token_spans(net)
        .into_iter()
        .filter(|(.., kind)| !is_trivia(*kind))
        .map(|(start, end, kind)| (kind, &net[start..end]));
    let (TokenKind::SimpleIdent, base) = tokens.next()? else { return None };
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
#[derive(Default, Clone)]
struct Scope {
    subst: HashMap<String, String>,
    bus_ports: HashMap<Name, BusPort>,
}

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
fn token_spans(text: &str) -> Vec<(usize, usize, TokenKind)> {
    let mut pos = 0usize;
    lexer::tokenize(text)
        .into_iter()
        .map(|tok| {
            let start = pos;
            pos += usize::from(tok.len);
            (start, pos, tok.kind)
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
    /// The bit, if the index is an integer literal, with or without a minus
    literal: Option<i32>,
}

/// Scans `text` for the bit-selects of the bus ports that `is_bus_port` names. A
/// part-select (`port[msb:lsb]`) is none: it stands in the port list of an instance,
/// where `bind_port` reads it from the syntax tree.
fn bus_port_selects(text: &str, is_bus_port: impl Fn(&Name) -> bool) -> Vec<BitSelect> {
    let spans = token_spans(text);
    let next_token = |mut i: usize| {
        while i < spans.len() && is_trivia(spans[i].2) {
            i += 1;
        }
        i
    };

    let mut selects = Vec::new();
    let mut i = 0usize;
    while i < spans.len() {
        let (start, end, kind) = spans[i];
        i += 1;
        if kind != TokenKind::SimpleIdent {
            continue;
        }
        let port = Name::resolve(&text[start..end]);
        let open = next_token(i);
        if !is_bus_port(&port) || spans.get(open).map(|span| span.2) != Some(TokenKind::OpenBracket)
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
        let literal = match index[..] {
            [literal] => token(literal).parse().ok(),
            [minus, literal] if spans[minus].2 == TokenKind::Minus => {
                token(literal).parse::<i32>().ok().map(|bit| -bit)
            }
            _ => None,
        };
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
    for select in bus_port_selects(text, |port| scope.bus_ports.contains_key(port)) {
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
    all_holes.extend(holes.iter().cloned());
    all_holes.sort_by_key(|(r, _)| r.start);

    let tokens = lexer::tokenize(text);
    let mut out = String::with_capacity(text.len());
    let mut pos = 0usize;
    let mut holes = all_holes.iter().peekable();

    for tok in tokens {
        let start = pos;
        let end = pos + usize::from(tok.len);
        pos = end;

        if let Some((range, replacement)) = holes.peek() {
            if start >= range.start && start < range.end {
                if start == range.start {
                    out.push_str(replacement);
                }
                if end >= range.end {
                    holes.next();
                }
                continue;
            }
        }

        let raw = &text[start..end];
        if tok.kind == TokenKind::SimpleIdent {
            if let Some(replacement) = scope.subst.get(raw) {
                out.push_str(replacement);
                continue;
            }
        }
        out.push_str(raw);
    }
    out
}

fn apply_rename(text: &str, scope: &Scope) -> String {
    render_with_holes(text, &[], scope)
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
/// comment. Requiring an exact width match (rather than "wide enough")
/// keeps the heuristic conservative: a plain scalar net, or a bus of the
/// wrong width, is left alone (bound/broadcast verbatim) rather than
/// guessed at.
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

/// Evaluate integer-only slice bounds without invoking model-body lowering.
/// Named parameter bounds are not yet resolved by this text-level elaborator.
fn fold_slice_bound(expr: &ast::Expr) -> Option<i32> {
    use ast::{BinaryOp, UnaryOp};
    if let Some(ConstExprValue::Int(value)) = expr.as_constexprval() {
        return Some(value);
    }
    match expr {
        ast::Expr::ParenExpr(expr) => fold_slice_bound(&expr.expr()?),
        ast::Expr::PrefixExpr(expr) => {
            let value = fold_slice_bound(&expr.expr()?)?;
            match expr.op_kind()? {
                UnaryOp::Neg => value.checked_neg(),
                UnaryOp::Identity => Some(value),
                UnaryOp::BitNegate => Some(!value),
                UnaryOp::Not => Some(i32::from(value == 0)),
            }
        }
        ast::Expr::BinExpr(expr) => {
            let lhs = fold_slice_bound(&expr.lhs()?)?;
            let rhs = fold_slice_bound(&expr.rhs()?)?;
            match expr.op_kind()? {
                BinaryOp::Addition => lhs.checked_add(rhs),
                BinaryOp::Subtraction => lhs.checked_sub(rhs),
                BinaryOp::Multiplication => lhs.checked_mul(rhs),
                BinaryOp::Division => lhs.checked_div(rhs),
                BinaryOp::Remainder => lhs.checked_rem(rhs),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Enumerate a range in its declared order, including descending ranges.
fn ordered_bits(first: i32, last: i32) -> impl Iterator<Item = i32> {
    let step = if first <= last { 1 } else { -1 };
    (0..=i64::from(first).abs_diff(i64::from(last)))
        .map(move |offset| (i64::from(first) + offset as i64 * step) as i32)
}

/// Bind bus ports to scalar identities before applying the caller's scope.
/// In particular `bus[2:3]` is two nodes, never a scalar string to broadcast.
fn bind_port(
    result: &mut HashMap<Name, PortBinding>,
    target: &TreeModule,
    caller: &TreeModule,
    port_name: &Name,
    net: &ast::Expr,
) -> anyhow::Result<()> {
    let text = net.syntax().text().to_string();
    let target_bus = target.buses.iter().find(|b| &b.base_name == port_name);
    let selected = match net {
        ast::Expr::PartSelectExpr(slice) => {
            let base = slice
                .base()
                .map(|p| p.syntax().text().to_string())
                .ok_or_else(|| anyhow::anyhow!("invalid bus slice '{text}'"))?;
            let range = slice
                .range()
                .and_then(|r| Some((fold_slice_bound(&r.start()?)?, fold_slice_bound(&r.end()?)?)))
                .ok_or_else(|| {
                    anyhow::anyhow!("bus slice '{text}' requires constant integer bounds")
                })?;
            let bus = caller
                .buses
                .iter()
                .find(|b| b.base_name == Name::resolve(&base))
                .ok_or_else(|| anyhow::anyhow!("bus slice '{text}' does not name a bus"))?;
            if !bus.contains_bit(range.0) || !bus.contains_bit(range.1) {
                anyhow::bail!("bus slice '{text}' is outside the declared range of '{base}'");
            }
            Some((base, range.0, range.1))
        }
        ast::Expr::PathExpr(_) => caller
            .buses
            .iter()
            .find(|b| b.base_name == Name::resolve(text.trim()))
            .map(|b| (text.clone(), b.msb, b.lsb)),
        _ => None,
    };
    let Some(bus) = target_bus else {
        if selected.is_some() {
            // Whole-bus scalar actuals are handled per instance-array element
            // by expand_instantiation. An explicit multi-bit slice is not scalar.
            if let ast::Expr::PartSelectExpr(_) = net {
                let (base, first, last) = selected.unwrap();
                if first != last {
                    anyhow::bail!("bus slice '{text}' cannot connect to scalar port '{port_name}'");
                }
                result.insert(port_name.clone(), PortBinding::Scalar(format!("{base}[{first}]")));
                return Ok(());
            }
        }
        result.insert(port_name.clone(), PortBinding::Scalar(text));
        return Ok(());
    };
    let Some((base, first, last)) = selected else {
        // Preserve the existing scalar-to-bus broadcast behavior.
        result.insert(
            port_name.clone(),
            PortBinding::Bus(
                ordered_bits(bus.msb, bus.lsb).map(|bit| (bit, text.clone())).collect(),
            ),
        );
        return Ok(());
    };
    if i64::from(bus.msb).abs_diff(i64::from(bus.lsb)) != i64::from(first).abs_diff(i64::from(last))
    {
        anyhow::bail!("width mismatch connecting '{text}' to bus port '{port_name}'");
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
    /// before handing it further down -- see `resolve_port_bindings`).
    fn raw_port_bindings(
        &mut self,
        caller: &TreeModule,
        target: &TreeModule,
        target_ast: &ast::ModuleDecl,
        unit: &ast::InstanceUnit,
    ) -> HashMap<Name, PortBinding> {
        let mut result = HashMap::new();
        let Some(port_conns) = unit.port_conns() else { return result };
        let conns: Vec<_> = port_conns.port_conns().collect();
        // in the order of the header: see `ast::ModuleDecl::header_port_names`
        let port_names = target_ast.header_port_names();

        if conns.iter().all(|c| c.name().is_none()) {
            for (name, conn) in port_names.iter().zip(conns.iter()) {
                if let Some(net) = conn.net() {
                    if let Err(error) = bind_port(&mut result, target, caller, name, &net) {
                        self.errors.push(error.to_string());
                    }
                }
            }
        } else {
            for conn in &conns {
                if let (Some(name), Some(net)) = (conn.name(), conn.net()) {
                    if let Err(error) =
                        bind_port(&mut result, target, caller, &name.as_name(), &net)
                    {
                        self.errors.push(error.to_string());
                    }
                }
            }
        }
        result
    }

    /// Same as `raw_port_bindings` but for `#(...)` parameter overrides.
    fn resolve_param_bindings(
        &self,
        target: &TreeModule,
        overrides: Option<ast::ParamOverrides>,
    ) -> HashMap<Name, String> {
        let mut result = HashMap::new();
        let Some(overrides) = overrides else { return result };
        let assigns: Vec<_> = overrides.param_assigns().collect();
        // without the local parameters: they are not counted in an assignment by order and
        // not set by one by name (Verilog-AMS 2023, 6.3.2 and 3.4.5), which is an error
        // that the collection of the names reports (`DefDiagnostic::LocalInstanceParam`)
        let param_names: Vec<Name> = target
            .items
            .iter()
            .filter_map(|it| match it {
                ModuleItem::Parameter(p) if !self.tree[*p].is_local => {
                    Some(self.tree[*p].name.clone())
                }
                _ => None,
            })
            .collect();

        if assigns.iter().all(|a| a.name().is_none()) {
            for (name, assign) in param_names.iter().zip(assigns.iter()) {
                if let Some(val) = assign.val() {
                    result.insert(name.clone(), val.syntax().text().to_string());
                }
            }
        } else {
            for assign in &assigns {
                if let (Some(name), Some(val)) = (assign.name(), assign.val()) {
                    let name = name.as_name();
                    if param_names.contains(&name) {
                        result.insert(name, val.syntax().text().to_string());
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

        for item in target_ast.module_items() {
            match item {
                // A body port-direction declaration (`inout p, n;`) only
                // ever names ports; when inlining an instance its ports are
                // bound to already-declared outer identities (or a fresh
                // internal net), so re-declaring them as ports here would
                // collide with that outer declaration -- drop entirely.
                ast::ModuleItem::BodyPortDecl(_) if !port_names.is_empty() => continue,
                ast::ModuleItem::Instantiation(nested) => {
                    out.push_str(&self.expand_instantiation(target_id, &nested, scope, prefix));
                }
                ast::ModuleItem::ParamDecl(decl) => {
                    let base = decl.syntax().text_range().start();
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
                    out.push_str(&render_with_holes(
                        &decl.syntax().text().to_string(),
                        &holes,
                        scope,
                    ));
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
                                Some(scope.subst.get(&key).cloned().unwrap_or(key))
                            }
                        })
                        .collect();
                    if !kept.is_empty() {
                        let discipline = decl
                            .discipline()
                            .map(|d| d.syntax().text().to_string())
                            .unwrap_or_default();
                        let width = decl
                            .width()
                            .map(|w| format!("{} ", w.syntax().text()))
                            .unwrap_or_default();
                        out.push_str(&format!("{discipline} {width}{};", kept.join(", ")));
                    }
                }
                other => out.push_str(&apply_rename(&other.syntax().text().to_string(), scope)),
            }
            out.push('\n');
        }
        out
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

        let param_raw = self.resolve_param_bindings(&target, inst.param_overrides());
        let param_binding: HashMap<Name, String> =
            param_raw.into_iter().map(|(k, v)| (k, apply_rename(&v, scope))).collect();

        let mut out = String::new();
        for unit in inst.instance_units() {
            let Some(unit_name) = unit.name() else { continue };
            let base_name = unit_name.as_name();

            let port_raw = self.raw_port_bindings(&parent, &target, &target_ast, &unit);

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
                if indices.len() > 1 {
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
                    Some(i) => format!("{prefix}{base_name}_{i}__"),
                    None => format!("{prefix}{base_name}__"),
                };
                out.push_str(&self.render_instance_content(
                    target_id,
                    &child_prefix,
                    &port_binding,
                    &param_binding,
                ));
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
        if !self.errors.contains(&error) {
            self.errors.push(error);
        }
    }

    /// Renders one instance's flattened body: a `Scope` covering every
    /// name the target module itself declares (ports bound to the caller's
    /// net, or a fresh internal net if left open; everything else
    /// prefixed) plus any fresh open-port net declarations, followed by
    /// the target's own (recursively expanded) items.
    fn render_instance_content(
        &mut self,
        target_id: ItemTreeId<TreeModule>,
        prefix: &str,
        port_binding: &HashMap<Name, PortBinding>,
        param_binding: &HashMap<Name, String>,
    ) -> String {
        let target = self.tree[target_id].clone();
        let mut scope = Scope::default();
        let mut extra_decls = Vec::new();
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
        let port_names: HashSet<Name> = target
            .nodes
            .iter()
            .filter(|n| n.is_port)
            .map(|n| {
                let s = n.name.to_string();
                match s.find('[') {
                    Some(i) => Name::resolve(&s[..i]),
                    None => n.name.clone(),
                }
            })
            .collect();

        for node in target.nodes.iter() {
            if !node.is_port {
                if !node.name.to_string().contains('[') {
                    // internal bus/array bits are renamed via their base name
                    // below (`buses`/`var_arrays`); only insert a direct entry
                    // here for genuinely scalar internal nets.
                    scope.subst.insert(node.name.to_string(), format!("{prefix}{}", node.name));
                }
                continue;
            }
            // A bus port's bits are grouped by base name below (in one
            // `scope.bus_ports` entry per base), so only scalar ports are
            // handled per-node here.
            if node.name.to_string().contains('[') {
                continue;
            }
            let bound = match port_binding.get(&node.name) {
                Some(PortBinding::Scalar(text)) => text.clone(),
                _ => {
                    let fresh = format!("{prefix}open__{}", node.name);
                    let discipline = node
                        .discipline(self.tree)
                        .map(|d| d.to_string())
                        .unwrap_or_else(|| "electrical".to_owned());
                    extra_decls.push(format!("{discipline} {fresh};"));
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
            for bit in lo..=hi {
                let text = bound_bits.get(&bit).cloned().unwrap_or_else(|| {
                    let bit_name = bus_bit_name(&bus.base_name, bit);
                    let fresh =
                        format!("{prefix}open__{}", bit_name.to_string().replace(['[', ']'], "_"));
                    let discipline = target
                        .nodes
                        .iter()
                        .find(|n| n.name == bit_name)
                        .and_then(|n| n.discipline(self.tree))
                        .map(|d| d.to_string())
                        .unwrap_or_else(|| "electrical".to_owned());
                    extra_decls.push(format!("{discipline} {fresh};"));
                    fresh
                });
                bits.insert(bit, text);
            }
            let by_index = ByIndex::new(&bits);
            scope.bus_ports.insert(bus.base_name.clone(), BusPort { bits, by_index });
        }

        // A bit of a bus port that an index selects which is no integer literal is a
        // bit of what the port is connected to. An open port is connected to nothing:
        // it has a new net for every bit, and none that the index could select.
        let is_open =
            |port: &Name| scope.bus_ports.get(port).map_or(false, |port| port.by_index.is_none());
        if scope.bus_ports.keys().any(is_open) {
            let text = self.module_ast(target.ast_id).syntax().text().to_string();
            let mut reported = HashSet::new();
            for select in bus_port_selects(&text, is_open) {
                if select.literal.is_none() && reported.insert(select.port.clone()) {
                    self.errors.push(format!(
                        "bus port '{}' of instance '{}' (module '{}') is left open, here or \
                         further up, and '{}' selects a bit of it with an index that is not an \
                         integer literal: connect the port to a bus or to a net",
                        select.port,
                        prefix.strip_suffix("__").unwrap_or(prefix),
                        target.name,
                        &text[select.range.clone()],
                    ));
                }
            }
        }

        // Bus *ports* are entirely handled above (per-bit) -- the bare
        // base name of a bus port never legally appears standalone in
        // Verilog-A (every use requires a bit-select), so it must not get
        // its own `scope.subst` entry.
        for bus in target.buses.iter().chain(target.var_arrays.iter()) {
            if port_names.contains(&bus.base_name) {
                continue;
            }
            scope
                .subst
                .entry(bus.base_name.to_string())
                .or_insert_with(|| format!("{prefix}{}", bus.base_name));
        }
        for item in &target.items {
            let renamed = match *item {
                ModuleItem::Variable(id) => Some(self.tree[id].name.clone()),
                ModuleItem::Parameter(id) => Some(self.tree[id].name.clone()),
                ModuleItem::Branch(id) => Some(self.tree[id].name.clone()),
                ModuleItem::Function(id) => Some(self.tree[id].name.clone()),
                ModuleItem::AliasParameter(id) => Some(self.tree[id].name.clone()),
                ModuleItem::NamedEvent(id) => Some(self.tree[id].name.clone()),
                ModuleItem::Genvar(id) => Some(self.tree[id].name.clone()),
                _ => None,
            };
            if let Some(name) = renamed {
                scope.subst.insert(name.to_string(), format!("{prefix}{name}"));
            }
        }

        let body = self.render_items(target_id, &scope, param_binding, &port_names, prefix);
        let mut out = extra_decls.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&body);
        out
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

        let items: Vec<_> = module_ast.module_items().collect();
        let base = module_ast.syntax().text_range().start();
        let full = module_ast.syntax().text().to_string();
        let rel_start = rel_range(base, items.first().unwrap().syntax().text_range()).start;
        let rel_end = rel_range(base, items.last().unwrap().syntax().text_range()).end;

        let body = self.render_items(
            module_id,
            &Scope::default(),
            &HashMap::new(),
            &Default::default(),
            "",
        );
        format!("{}{}{}", &full[..rel_start], body, &full[rel_end..])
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
            ("a[0:2]", "width mismatch"),
            ("a[3:4]", "outside the declared range"),
            ("a[0:x]", "constant integer bounds"),
            ("a[0:1/0]", "constant integer bounds"),
            ("missing[0:1]", "does not name a bus"),
            ("a", "width mismatch"),
        ] {
            let error = match CompilationDB::new_virtual(&source(actual, "0:1")) {
                Ok(_) => panic!("accepted invalid slice {actual}"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(message), "{error}");
        }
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
            ("p", "p", "p"),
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
}
