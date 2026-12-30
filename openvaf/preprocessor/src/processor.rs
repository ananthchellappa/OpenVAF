use std::io;
use std::iter::once;
use std::sync::Arc;

use ahash::AHashMap;
use stdx::{impl_debug_display, impl_idx_from};
use text_size::{TextRange, TextSize};
use tokens::parser::SyntaxKind;
use tokens::SyntaxKind::L_PAREN;
// use tracing::{debug, debug_span, trace};
use typed_index_collections::{TiSlice, TiVec};
use vfs::va_std::COMMAND_LINE_MACROS;
use vfs::{FileId, VfsPath};

use crate::diagnostics::PreprocessorDiagnostic::{self, MacroArgumentCountMismatch, MacroNotFound};
use crate::directives::{expected_arguments, transition_time, KEYWORD_VERSIONS, TRANSITION_TIME};
use crate::grammar::{parse_condition, parse_define, parse_include, parse_macro_call};
use crate::parser::{CompilerDirective, LineDirective, Parser, PreprocessorToken};
use crate::sourcemap::{CtxSpan, FileSpan, SourceContext, SourceMap};
use crate::{Diagnostics, FileReadError, ScopedTextArea, SourceProvider, Token};

pub(crate) struct Processor<'a> {
    pub(crate) source_map: SourceMap,
    sources: &'a dyn SourceProvider,
    arena: &'a ScopedTextArea,
    macros: AHashMap<&'a str, Macro<'a>>,
    include_dirs: Arc<[VfsPath]>,
    /// The macros whose text is being read, the outermost first
    active_macros: Vec<&'a str>,
    /// How many files deep the file that is being read is included
    include_depth: u32,
    /// Whether an include was deeper than [`MAX_INCLUDE_DEPTH`]. No file is included after that.
    include_limit_hit: bool,
    /// The conditionals, macro calls, parentheses and signs that are open at the place
    /// that is being read
    pub(crate) nesting: Nesting,
    /// `` `default_transition ``: how many tokens stand in front of the directive in the
    /// text that leaves the preprocessor, and its transition time
    pub(crate) default_transitions: Vec<(usize, f64)>,
    /// The files that are being read, the one that includes before the one that is
    /// included: the last is "the current input file" of `` `__FILE__ `` and `` `__LINE__ ``
    inputs: Vec<Input<'a>>,
}

/// A file that is being read, for `` `__FILE__ `` and `` `__LINE__ `` (Verilog-AMS 2023, 10.7)
struct Input<'a> {
    ctx: SourceContext,
    file: FileId,
    src: &'a str,
    /// A place in `src` and the number of its line: the lines are counted from there
    counted: (TextSize, u32),
    /// The name of the file that a `` `line `` directive gave, as the string literal that
    /// it is there
    name: Option<&'a str>,
}

impl<'a> Input<'a> {
    /// "`__LINE__ expands to the current input line number, in the form of a simple decimal
    /// number." The number of the line that `offset` stands in.
    fn line(&mut self, offset: TextSize) -> u32 {
        let offset = offset.min(TextSize::of(self.src));
        let (at, line) = self.counted;
        let lines = |range: TextRange| self.src[range].bytes().filter(|c| *c == b'\n').count();
        if offset >= at {
            let line = line.saturating_add(lines(TextRange::new(at, offset)) as u32);
            self.counted = (offset, line);
            line
        } else {
            // the call of a macro, behind a call among its arguments on a later line
            line.saturating_sub(lines(TextRange::new(offset, at)) as u32)
        }
    }

    /// "`__FILE__ expands to the name of the current input file, in the form of a string
    /// literal. This is the path by which a tool opened the file, not the short name
    /// specified in `include or as a tool's input file name argument."
    fn name(&self, sources: &dyn SourceProvider) -> Arc<str> {
        if let Some(literal) = self.name {
            return Arc::from(literal);
        }
        let path = sources.file_path(self.file).to_string();
        let mut literal = String::with_capacity(path.len() + 2);
        literal.push('"');
        for c in path.chars() {
            // a path of Windows has the character that begins an escape sequence
            if matches!(c, '"' | '\\') {
                literal.push('\\')
            }
            literal.push(c)
        }
        literal.push('"');
        Arc::from(literal)
    }

    /// `` `line number "name" level ``: the line that follows the directive has that number
    /// and belongs to that file (IEEE Std 1364). `args_end` is where the arguments of the
    /// directive end.
    fn renumber(&mut self, args_end: TextSize, number: u32, name: &'a str) {
        let rest = &self.src[usize::from(args_end)..];
        let next_line = rest.find('\n').map_or(rest.len(), |pos| pos + 1);
        self.counted = (args_end + TextSize::try_from(next_line).unwrap(), number);
        self.name = Some(name);
    }
}

/// `` `__FILE__ `` and `` `__LINE__ `` are called as macros are. Their names are those of
/// compiler directives ("The following compiler directives are supported", Verilog-AMS
/// 2023, 10.1), which no macro can have.
pub(crate) fn is_file_or_line(name: &str) -> bool {
    matches!(name, "__FILE__" | "__LINE__")
}

/// How many conditionals, calls of macros and parentheses and signs of the time of a
/// `` `default_transition `` may be open at one place, all of them together. The
/// preprocessor calls itself once for each of them, on the stack of the compile: without
/// a limit 130,000 conditionals in one another filled its 256 megabytes (debug build),
/// and the compiler was stopped by the system.
///
/// The count is kept here and not in the functions that call themselves: where the
/// compile runs on the stack of the caller (under a limit of the address space), as many
/// levels fit in that stack as did before there was a count.
pub(crate) const MAX_NESTING: u32 = 10_000;

/// What is open at a place of the text: a level of the nesting each
#[derive(Clone, Copy)]
pub(crate) enum Level {
    /// `` `ifdef `` or `` `ifndef `` of a text that is read, up to its `` `endif ``. Its
    /// `` `else `` and each `` `elsif `` are no level of their own. A conditional of a
    /// part that is skipped is none: such a part is read for its `` `endif `` by a loop,
    /// however deep its conditionals stand in one another.
    Conditional,
    /// The call of a macro whose arguments are being read, or that is being expanded: a
    /// call among its arguments or in the text of the macro is the next level
    MacroCall,
    /// A parenthesis of the time of a `` `default_transition ``
    Parenthesis,
    /// A sign in front of an operand of that time
    Sign,
}

/// The levels that are open at the place that is being read, counted together: the text
/// of an included file and the text of a macro go on with the count of the place that
/// includes or calls them.
///
/// Where one more than [`MAX_NESTING`] would be open, that is the one error of the
/// source. Nothing else of it is read then: the loops that read a file, a conditional, a
/// call and the text of a macro end where [`Nesting::passed`] says so, no further call is
/// expanded ([`Nesting::enter`] refuses it), and [`Processor::run`] drops the tokens and
/// what was reported behind the error on the way out of the levels.
///
/// `passed` and `reported` are two fields and no `Option<usize>`: with such a field the
/// compiler laid the count out in front of every other field of the [`Processor`], whose
/// `source_map` was then no longer at its beginning, and the frame of each function that
/// uses the source map was larger by a pointer to it. That was 16 bytes for each level of
/// a macro call that is expanded (debug build).
#[derive(Default)]
pub(crate) struct Nesting {
    /// How many levels of each kind are open, in the order of [`Level`]
    open: [u32; 4],
    /// Whether the limit was passed
    passed: bool,
    /// The number of diagnostics up to the error of the limit, where it was passed
    reported: usize,
}

impl Nesting {
    /// A level begins at `span`. `false` if it is one more than [`MAX_NESTING`], which is
    /// reported to `err`, or if the limit was passed before: the level is not open then,
    /// and nothing of it is to be read.
    pub(crate) fn enter(&mut self, level: Level, span: CtxSpan, err: &mut Diagnostics) -> bool {
        if self.passed {
            return false;
        }
        if self.open.iter().sum::<u32>() < MAX_NESTING {
            self.open[level as usize] += 1;
            return true;
        }
        // the kinds that are open here, with that of the level that is not
        let mut open = self.open;
        open[level as usize] += 1;
        let [conditionals, calls, parentheses, signs] = open.map(|open| open != 0);
        let of_the_time = match (parentheses, signs) {
            (true, true) => Some("the parentheses and signs of `default_transition"),
            (true, false) => Some("the parentheses of `default_transition"),
            (false, true) => Some("the signs of `default_transition"),
            (false, false) => None,
        };
        let kinds =
            [conditionals.then_some("conditionals"), calls.then_some("macro calls"), of_the_time];
        let nested: Vec<&str> = kinds.into_iter().flatten().collect();
        err.push(PreprocessorDiagnostic::NestingTooDeep {
            nested: nested.join(" and "),
            limit: MAX_NESTING,
            span,
        });
        self.passed = true;
        self.reported = err.len();
        false
    }

    /// A level that [`Nesting::enter`] has opened ends
    pub(crate) fn leave(&mut self, level: Level) {
        self.open[level as usize] -= 1;
    }

    /// `count` levels of a kind that [`Nesting::enter`] has opened end together
    pub(crate) fn leave_all(&mut self, level: Level, count: u32) {
        self.open[level as usize] -= count;
    }

    /// Whether the limit was passed: nothing else of the source is read
    pub(crate) fn passed(&self) -> bool {
        self.passed
    }
}

/// How deep files may include one another. A file that includes itself reaches any limit.
pub(crate) const MAX_INCLUDE_DEPTH: u32 = 100;

impl<'a> Processor<'a> {
    pub fn new(
        storage: &'a ScopedTextArea,
        root_file: FileId,
        sources: &'a dyn SourceProvider,
    ) -> Result<Self, FileReadError> {
        let src = sources.file_text(root_file)?;
        let src = storage.ensure(src);
        let macros = sources
            .macro_flags(root_file)
            .iter()
            // a flag `NAME=VALUE` is defined by the file of the command line macros
            .filter(|flag| !flag.contains('='))
            .map(|name| -> (&str, Macro) {
                (
                    storage.ensure(name.clone()),
                    Macro { head: 0.into(), span: CtxSpan::dummy(), body: vec![], arg_cnt: 0 },
                )
            })
            .collect();
        let res = Self {
            source_map: SourceMap::new(root_file, TextSize::of(src)),
            macros,
            arena: storage,
            sources,
            include_dirs: sources.include_dirs(root_file),
            active_macros: Vec::new(),
            include_depth: 0,
            include_limit_hit: false,
            nesting: Nesting::default(),
            default_transitions: Vec::new(),
            inputs: Vec::new(),
        };
        Ok(res)
    }

    pub fn run(&mut self, file: FileId) -> (Vec<Token>, Diagnostics) {
        let working_dir = self.sources.file_path(file).parent().unwrap();

        let mut err = Diagnostics::new();
        let mut dst = Vec::new();
        self.define_command_line_macros(file, &mut err);
        let parser =
            Parser::new(self.arena.get(0), SourceContext::ROOT, working_dir, &mut dst, &mut err);
        self.process_file(parser, &mut err);

        if self.nesting.passed {
            // The source is nested too deep, and its rest was not read. Nothing of it
            // leaves: the parser would report the half of a text. What was reported
            // behind the error, on the way out of the levels, is of that rest too.
            err.truncate(self.nesting.reported);
            dst.clear();
            self.default_transitions.clear();
        }
        (self.keep_tokens_apart(dst), err)
    }

    /// The text that the tokens make reads as the tokens: a file with an instantiation is
    /// read a second time from that text, and `--expand` prints it for another tool.
    ///
    /// Two tokens that stand side by side in one text do. The others are the ends of what
    /// a macro left: the text of a macro and what follows its call (`` x`N ``), the texts of
    /// two macros (`` `T`N ``), an argument and the text around it. Where two such tokens
    /// would read as something else (`1` and `2` as `12`, `<` and `=` as `<=`, `/` and `/`
    /// as a comment), a blank that the preprocessor makes stands between them, and a
    /// newline behind a comment to the end of the line that ends the text of a macro
    /// (`` `define VT 0.025 // volts ``), which would take in what follows the call.
    fn keep_tokens_apart(&mut self, tokens: Vec<Token>) -> Vec<Token> {
        let mut dst: Vec<Token> = Vec::with_capacity(tokens.len());
        let mut files = Vec::new();
        let mut directive = 0;
        for (pos, token) in tokens.into_iter().enumerate() {
            // the directives count the tokens in front of them
            while let Some((at, _)) = self.default_transitions.get_mut(directive) {
                if *at != pos {
                    break;
                }
                *at = dst.len();
                directive += 1;
            }
            if let Some(blank) = self.blank_between(&dst, token, &mut files) {
                let made_for = token.span;
                let at = self.source_map.made_call_site(made_for.ctx).unwrap_or(made_for);
                let span = self.source_map.add_made_ctx(Arc::from(blank), at);
                dst.push(Token { kind: SyntaxKind::WHITESPACE, span });
            }
            dst.push(token);
        }
        for (at, _) in &mut self.default_transitions[directive..] {
            *at = dst.len();
        }
        dst
    }

    /// The blank that has to stand between the last of `tokens` and `next`, which follows
    /// it (see [`Processor::keep_tokens_apart`])
    fn blank_between(
        &self,
        tokens: &[Token],
        next: Token,
        files: &mut Vec<(FileId, Arc<str>)>,
    ) -> Option<&'static str> {
        let prev = *tokens.last()?;
        // side by side in one text: they were read from it as they are
        if prev.span.ctx == next.span.ctx && prev.span.range.end() == next.span.range.start() {
            return None;
        }
        if prev.kind == SyntaxKind::COMMENT {
            // a comment to the end of the line ends at a newline, or at the backslash in
            // front of one
            let to_the_end_of_the_line = self.token_text(prev, files)?.starts_with("//");
            let next = self.token_text(next, files)?;
            let ends = next.starts_with('\n') || next.starts_with("\\\n");
            return (to_the_end_of_the_line && !ends).then_some("\n");
        }
        if prev.kind.is_trivia() || next.kind == SyntaxKind::WHITESPACE {
            return None;
        }

        // the tokens in front that nothing separates, and `next`
        let start = tokens.iter().rposition(|token| token.kind.is_trivia()).map_or(0, |i| i + 1);
        let mut text = String::new();
        let mut written = Vec::with_capacity(tokens.len() - start + 1);
        for &token in tokens[start..].iter().chain(once(&next)) {
            let token = self.token_text(token, files)?;
            written.push(TextSize::of(&*token));
            text.push_str(&token);
        }
        let read = lexer::tokenize(&text);
        let same = read.len() == written.len()
            && read.iter().zip(&written).all(|(read, written)| read.len == *written);
        (!same).then_some(" ")
    }

    /// The text of a token that leaves the preprocessor
    fn token_text(&self, token: Token, files: &mut Vec<(FileId, Arc<str>)>) -> Option<String> {
        if let Some(made) = self.source_map.made_text(token.span.ctx) {
            return Some(made[token.span.range].to_owned());
        }
        let FileSpan { file, range } = token.span.to_file_span(&self.source_map);
        let text = match files.iter().find(|(known, _)| *known == file) {
            Some((_, text)) => text.clone(),
            None => {
                let text = self.sources.file_text(file).ok()?;
                files.push((file, text.clone()));
                text
            }
        };
        Some(text[range].to_owned())
    }

    /// `-D NAME=VALUE`: the macros of the command line that have a text are the `` `define ``
    /// lines of a file of their own ([`COMMAND_LINE_MACROS`]). It is read in front of the
    /// root file, so that the text of such a macro is source text like any other.
    fn define_command_line_macros(&mut self, root_file: FileId, errors: &mut Diagnostics) {
        if !self.sources.macro_flags(root_file).iter().any(|flag| flag.contains('=')) {
            return;
        }
        let path = VfsPath::new_virtual_path(COMMAND_LINE_MACROS.to_owned());
        let file = self.sources.file_id(path.clone());
        match self.sources.file_text(file) {
            Ok(src) => {
                let src = self.arena.ensure(src);
                let workdir = path.parent().unwrap();
                let decl = FileSpan { file, range: TextRange::up_to(TextSize::of(src)) };
                let ctx = self.source_map.add_ctx(decl, CtxSpan::dummy());
                // The file holds only `define lines (a text has no line breaks), so its
                // tokens are the whitespace between them. They are dropped, the root file
                // starts the output.
                let mut whitespace = Vec::new();
                let parser = Parser::new(src, ctx, workdir, &mut whitespace, errors);
                self.process_file(parser, errors);
            }
            Err(FileReadError::Io(error)) => errors.push(PreprocessorDiagnostic::FileNotFound {
                file: path.to_string(),
                error,
                span: None,
            }),
            Err(FileReadError::InvalidTextFormat(err)) => errors
                .push(PreprocessorDiagnostic::InvalidTextFormat { file: path, span: None, err }),
        }
    }

    pub(crate) fn is_macro_defined(&mut self, name: &'a str) -> bool {
        // `__FILE__ and `__LINE__ expand to a text as a macro does: `ifdef finds them
        self.macros.contains_key(name) || is_file_or_line(name)
    }

    pub(crate) fn include_file(
        &mut self,
        path: &str,
        span: CtxSpan,
        dst: &mut Vec<Token>,
        errors: &mut Diagnostics,
        workdir: &VfsPath,
    ) -> Result<(), (FileReadError, Option<VfsPath>)> {
        let mut include_dirs = once(workdir).chain(&*self.include_dirs);
        let found = loop {
            if let Some(dir) = include_dirs.next() {
                if let Some(path) = dir.join(path) {
                    let file = self.sources.file_id(path.clone());
                    match self.sources.file_text(file) {
                        Ok(contents) => break Some((contents, file)),
                        Err(FileReadError::Io(io::ErrorKind::NotFound)) => (),
                        Err(err) => return Err((err, Some(path))),
                    }
                }
            } else {
                break None;
            }
        };
        let (src, file) = found.ok_or((FileReadError::Io(io::ErrorKind::NotFound), None))?;
        if self.include_limit_hit {
            // The error is already reported. A file that includes itself twice would double the
            // number of includes at every level
            return Ok(());
        }
        if self.include_depth == MAX_INCLUDE_DEPTH {
            // Without a limit a file that includes itself is read until the stack is full
            self.include_limit_hit = true;
            errors.push(PreprocessorDiagnostic::IncludeTooDeep { limit: MAX_INCLUDE_DEPTH, span });
            return Ok(());
        }
        let src = self.arena.ensure(src);
        let workdir = self.sources.file_path(file).parent().unwrap();

        let ctx = self
            .source_map
            .add_ctx(FileSpan { file, range: TextRange::up_to(TextSize::of(src)) }, span);

        let parser = Parser::new(src, ctx, workdir, dst, errors);
        self.include_depth += 1;
        self.process_file(parser, errors);
        self.include_depth -= 1;

        Ok(())
    }

    pub(crate) fn define_macro(
        &mut self,
        name: &'a str,
        def: Macro<'a>,
        diagnostics: &mut Diagnostics,
    ) {
        let span = def.head_span();
        if let Some(old) = self.macros.insert(name, def) {
            diagnostics.push(PreprocessorDiagnostic::MacroOverwritten {
                old: old.head_span(),
                new: span,
                name: name.to_owned(),
            })
        }
    }

    fn process_macro_token(
        &mut self,
        token: &ParsedTokenKind<'a>,
        span: CtxSpan,
        args: &TiSlice<MacroArg, Vec<Token>>,
        dst: &mut Vec<Token>,
        errors: &mut Diagnostics,
    ) {
        match *token {
            ParsedTokenKind::ResolvedToken(kind) => dst.push(Token { kind, span }),
            ParsedTokenKind::ArgumentReference(arg) => {
                dst.extend(&args[arg]);
            }
            ParsedTokenKind::MacroCall(ref call) => self.call_macro(call, span, args, dst, errors),
        }
    }

    pub(crate) fn call_macro(
        &mut self,
        call: &MacroCall<'a>,
        span: CtxSpan,
        args: &TiSlice<MacroArg, Vec<Token>>,
        dst: &mut Vec<Token>,
        errors: &mut Diagnostics,
    ) {
        // The call is a level of the nesting: a call among its arguments or in the text
        // of the macro is expanded by this function again
        if !self.nesting.enter(Level::MacroCall, span, errors) {
            return;
        }
        if is_file_or_line(call.name) {
            self.file_or_line(call, span, args, dst, errors);
        } else if self.active_macros.contains(&call.name) {
            // A macro whose text calls the macro again, itself or by way of another macro,
            // has no end: the call is an error and gives no text
            errors
                .push(PreprocessorDiagnostic::MacroRecursion { name: call.name.to_owned(), span });
        } else if let Some(def) = self.macros.get(&call.name).cloned() {
            let new_args = self.call_arguments(call, span, args, errors);

            if new_args.len() == def.arg_cnt || def.arg_cnt == 0 {
                let ctx = self.source_map.add_ctx(def.span.to_file_span(&self.source_map), span);
                // the arguments are read above: `MAX(`MAX(a, b), c) is no recursion
                self.active_macros.push(call.name);
                for ParsedToken { kind, range } in &def.body {
                    let span = CtxSpan { range: range - def.span.range.start(), ctx };
                    self.process_macro_token(kind, span, &new_args, dst, errors)
                }
                self.active_macros.pop();
                if def.arg_cnt == 0 {
                    // The macro has no formal arguments: the list that follows its call is
                    // none of it, and stays behind its text as it is written
                    self.keep_list(call, span, new_args, dst);
                }
            } else {
                errors.push(MacroArgumentCountMismatch {
                    expected: def.arg_cnt,
                    found: new_args.len(),
                    span,
                })
            }
        } else {
            errors.push(MacroNotFound { name: call.name.to_owned(), span })
        }
        self.nesting.leave(Level::MacroCall);
    }

    /// The text of each argument of a call, with the macros in it expanded
    fn call_arguments(
        &mut self,
        call: &MacroCall<'a>,
        span: CtxSpan,
        args: &TiSlice<MacroArg, Vec<Token>>,
        errors: &mut Diagnostics,
    ) -> TiVec<MacroArg, Vec<Token>> {
        let parent_ctx_span = self.source_map.ctx_data(span.ctx).decl.range.start();
        call.arg_bindings
            .iter()
            .map(|(arg, _decl)| {
                let mut dst = Vec::new();
                for ParsedToken { kind, range } in arg {
                    // trace!(range = debug(range), "Arg token");
                    let span = CtxSpan { range: range - parent_ctx_span, ctx: span.ctx };
                    self.process_macro_token(kind, span, args, &mut dst, errors)
                }
                dst
            })
            .collect()
    }

    /// `` `__FILE__ `` and `` `__LINE__ `` (Verilog-AMS 2023, 10.7): "`__FILE__ expands to the
    /// name of the current input file, in the form of a string literal." "`__LINE__ expands
    /// to the current input line number, in the form of a simple decimal number."
    ///
    /// The text is that of no file. It is kept with the source map
    /// ([`SourceMap::add_made_ctx`]) as the text of a macro is, and for a message it stands
    /// where the call stands.
    ///
    /// The current input file is the one that is being read, and its current line is that
    /// of the call. In the text of a macro that is the line where the macro is called in
    /// that file: the text of a macro is no input.
    fn file_or_line(
        &mut self,
        call: &MacroCall<'a>,
        span: CtxSpan,
        args: &TiSlice<MacroArg, Vec<Token>>,
        dst: &mut Vec<Token>,
        errors: &mut Diagnostics,
    ) {
        let Some(input) = self.inputs.last_mut() else { return };
        let mut at = span;
        while at.ctx != input.ctx {
            match self.source_map.ctx_data(at.ctx).call_site {
                Some(call_site) => at = call_site,
                None => break,
            }
        }
        let (kind, text) = if call.name == "__LINE__" {
            (SyntaxKind::INT_NUMBER, Arc::from(input.line(at.range.start()).to_string()))
        } else {
            (SyntaxKind::STR_LIT, input.name(self.sources))
        };
        let made = self.source_map.add_made_ctx(text, span);
        dst.push(Token { kind, span: made });
        // neither has an argument: a list behind the call is none of it
        let new_args = self.call_arguments(call, span, args, errors);
        self.keep_list(call, span, new_args, dst);
    }

    /// The list that follows the call of a macro without formal arguments (`` `define FUNC max ``,
    /// `` `FUNC(a, b) ``): its parentheses and commas with the place that they have in the file,
    /// and between them what was read as the arguments of the call.
    fn keep_list(
        &mut self,
        call: &MacroCall<'a>,
        span: CtxSpan,
        args: TiVec<MacroArg, Vec<Token>>,
        dst: &mut Vec<Token>,
    ) {
        let ctx_start = self.source_map.ctx_data(span.ctx).decl.range.start();
        let mut args = args.into_iter();
        for &(kind, range) in &call.list {
            // an argument ends at a comma or at the parenthesis that closes the list
            if kind != L_PAREN {
                dst.extend(args.next().into_iter().flatten());
            }
            dst.push(Token { kind, span: CtxSpan { range: range - ctx_start, ctx: span.ctx } });
        }
        // a list without its end: what was read of it
        dst.extend(args.flatten());
    }

    /// `` `default_transition transition_time ``: "This directive specifies the default value
    /// for rise and fall time for the transition filter" (Verilog-AMS 2023, 10.3). The one
    /// of the directives of a line that changes an analog block: the time is kept with
    /// the place of the directive, for the modules that follow it ("the default rise and
    /// fall times for a transition filter are derived from the transition_time value of
    /// the directive which immediately precedes the transition filter").
    ///
    /// Its argument is the rest of the line. The macros in it are expanded like any other
    /// text, and nothing of it is left in the text.
    fn default_transition(&mut self, p: &mut Parser<'a, '_>, err: &mut Diagnostics) {
        let name = p.current_text();
        let name_span = p.current_span();
        p.bump();
        let first = p.dst.len();
        let start = p.current_range().start();
        while p.at_directive_argument() && !self.nesting.passed() {
            self.process_token(p, err)
        }
        if self.nesting.passed() {
            return;
        }
        let end = p.previous_range().end();
        let args = p.dst.split_off(first);
        let span = if args.is_empty() {
            name_span
        } else {
            CtxSpan { range: TextRange::new(start, end.max(start)), ctx: p.ctx() }
        };

        // "it can be used only outside of module definitions"
        let count = |kind| p.dst.iter().filter(|token| token.kind == kind).count();
        if count(SyntaxKind::MODULE_KW) > count(SyntaxKind::ENDMODULE_KW) {
            let span = name_span;
            err.push(PreprocessorDiagnostic::DirectiveInModule { name: name.to_owned(), span });
            return;
        }

        let texts: Vec<(SyntaxKind, Arc<str>, TextRange, CtxSpan)> = args
            .iter()
            .filter(|token| !token.kind.is_trivia())
            .filter_map(|token| {
                // `__LINE__ is a number too
                if let Some(made) = self.source_map.made_text(token.span.ctx) {
                    return Some((token.kind, made.clone(), token.span.range, token.span));
                }
                let FileSpan { file, range } = token.span.to_file_span(&self.source_map);
                Some((token.kind, self.sources.file_text(file).ok()?, range, token.span))
            })
            .collect();
        let tokens: Vec<(SyntaxKind, &str, CtxSpan)> =
            texts.iter().map(|(kind, text, range, span)| (*kind, &text[*range], *span)).collect();
        match transition_time(&tokens, &mut self.nesting, err) {
            Some(time) => self.default_transitions.push((first, time)),
            // its parentheses and signs pass the limit of the nesting: that is the error
            None if self.nesting.passed() => (),
            None => err.push(PreprocessorDiagnostic::InvalidDirectiveArguments {
                name: name.to_owned(),
                expected: TRANSITION_TIME,
                span,
            }),
        }
    }

    pub(crate) fn process_file(&mut self, mut p: Parser<'a, '_>, err: &mut Diagnostics) {
        self.inputs.push(Input {
            ctx: p.ctx(),
            file: self.source_map.ctx_data(p.ctx()).decl.file,
            src: p.src(),
            counted: (0.into(), 1),
            name: None,
        });
        while !p.at(PreprocessorToken::Eof) && !self.nesting.passed() {
            self.process_token(&mut p, err)
        }
        // "the expansions of `__FILE__ and `__LINE__ revert to the values they had before
        // the `include"
        self.inputs.pop();
    }

    pub(crate) fn process_token(&mut self, p: &mut Parser<'a, '_>, err: &mut Diagnostics) {
        match p.current() {
            PreprocessorToken::Define { end } => {
                if let Some((name, def)) = parse_define(p, err, &mut self.nesting, end) {
                    if name == "define"
                        || CompilerDirective::of(name) != CompilerDirective::Macro
                        || is_file_or_line(name)
                    {
                        // The names of the directives are taken: such a macro could not be
                        // called, `line is the directive (IEEE Std 1364-2005, 19.3.1)
                        err.push(PreprocessorDiagnostic::MacroNamedLikeDirective {
                            name: name.to_owned(),
                            span: def.head_span(),
                        })
                    } else {
                        self.define_macro(name, def, err)
                    }
                }
            }
            PreprocessorToken::CompilerDirective => match p.compiler_directive() {
                CompilerDirective::Include => {
                    if let Some((file_name, range)) = parse_include(p, err) {
                        let span = CtxSpan { range, ctx: p.ctx() };
                        match self.include_file(file_name, span, p.dst, err, &p.working_dir) {
                            Ok(_) => (),
                            Err((FileReadError::InvalidTextFormat(err_msg), file)) => {
                                err.push(PreprocessorDiagnostic::InvalidTextFormat {
                                    file: file.unwrap(),
                                    span: Some(span),
                                    err: err_msg,
                                })
                            }
                            Err((FileReadError::Io(kind), file)) => {
                                err.push(PreprocessorDiagnostic::FileNotFound {
                                    file: file.map_or_else(
                                        || file_name.to_owned(),
                                        |path| path.to_string(),
                                    ),
                                    error: kind,
                                    span: Some(span),
                                })
                            }
                        }
                    }
                }
                // the directive is passed by `parse_condition`, which marks it where it is
                // one conditional too many
                CompilerDirective::IfDef => {
                    // let _span = debug_span!("preprocessing `ifdef");
                    // let _tspan = _span.enter();
                    parse_condition(p, err, self, false);
                }
                CompilerDirective::IfNotDef => {
                    // let _span = debug_span!("preprocessing `ifndef");
                    // let _tspan = _span.enter();
                    parse_condition(p, err, self, true);
                }
                CompilerDirective::Undef => {
                    p.bump();
                    let name = p.current_text();
                    let span = p.current_span();
                    // The name of a macro follows. Any other token is an error and stays
                    // text of the source.
                    if !p.expect(PreprocessorToken::SimpleIdent, "an identifier", err) {
                        return;
                    }
                    if name.starts_with("__VAMS_") {
                        // "The `undef compiler directive shall have no effect on predefined
                        // Verilog-AMS macros" (Verilog-AMS 2023, 10.4)
                    } else if self.macros.contains_key(name) {
                        self.macros.remove(name);
                    } else {
                        err.push(PreprocessorDiagnostic::MacroNotDefined {
                            name: name.to_owned(),
                            span,
                        })
                    }
                }
                // read and without an effect: see directives.rs
                CompilerDirective::Ignored => {
                    // `resetall sets the compiler directives back to their defaults (IEEE
                    // Std 1364). That of `default_transition is no time: "If a
                    // `default_transition directive is not used in the description,
                    // transition_time is controlled by the simulator." (Verilog-AMS 2023,
                    // 10.3)
                    if p.current_text() == "`resetall" && !self.default_transitions.is_empty() {
                        self.default_transitions.push((p.dst.len(), 0.0));
                    }
                    p.bump()
                }
                CompilerDirective::IgnoredLine(LineDirective::DefaultTransition) => {
                    self.default_transition(p, err)
                }
                CompilerDirective::IgnoredLine(directive) => {
                    let name = p.current_text();
                    let name_span = p.current_span();
                    p.bump();
                    let (args, range, calls_macro) = p.bump_rest_of_line();
                    let span =
                        if args.is_empty() { name_span } else { CtxSpan { range, ctx: p.ctx() } };
                    // the text of a macro among the arguments is not known here
                    let expected =
                        if calls_macro { None } else { expected_arguments(directive, &args) };
                    if let Some(expected) = expected {
                        err.push(PreprocessorDiagnostic::InvalidDirectiveArguments {
                            name: name.to_owned(),
                            expected,
                            span,
                        });
                    } else if directive == LineDirective::BeginKeywords
                        && !calls_macro
                        && !KEYWORD_VERSIONS.contains(&args[0])
                    {
                        err.push(PreprocessorDiagnostic::UnknownKeywordsVersion {
                            name: args[0].to_owned(),
                            span,
                        });
                    } else if directive == LineDirective::Line && !calls_macro {
                        // "A `line directive (as defined in IEEE Std 1364 Verilog) changes
                        // `__LINE__ and may change `__FILE__ as well." (Verilog-AMS 2023,
                        // 10.7). A message names the real file and line all the same.
                        if let (Some(input), Ok(number)) = (self.inputs.last_mut(), args[0].parse())
                        {
                            input.renumber(range.end(), number, args[1]);
                        }
                    }
                }
                CompilerDirective::Macro => {
                    // the end first: the address of the count is not kept over a call
                    let end = p.end();
                    let (call, range) = parse_macro_call(p, err, &[], &mut self.nesting, end);
                    let span = CtxSpan { range, ctx: p.ctx() };
                    // Where the nesting has passed its limit in the calls among the
                    // arguments, nothing is expanded: `call_macro` begins no level then.
                    self.call_macro(&call, span, TiSlice::from_ref(&[]), p.dst, err);
                    // `T `N is `real x`: the blanks behind the call stay behind its text
                    p.save_trivia_behind_previous(err);
                }

                // `else, `elsif, `endif: no conditional is open here
                _ => {
                    err.push(PreprocessorDiagnostic::DirectiveWithoutIfdef {
                        name: p.current_text().to_owned(),
                        span: p.current_span(),
                    });
                    p.bump()
                }
            },

            _ => p.save_token(err),
        }
    }
}

pub(crate) type MacroArgs<'s> = TiVec<MacroArg, (Vec<ParsedToken<'s>>, TextRange)>;

/// The number of a parameter of a macro. A macro has as many parameters as its definition
/// names: Syntax 10-3 of Verilog-AMS 2023 has no limit of their number.
#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Hash)]
pub(crate) struct MacroArg(u32);

impl_idx_from!(MacroArg(u32));
impl_debug_display!(c@MacroArg => "arg{}",c.0);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ParsedToken<'s> {
    pub(crate) range: TextRange,
    pub(crate) kind: ParsedTokenKind<'s>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ParsedTokenKind<'s> {
    ResolvedToken(SyntaxKind),
    ArgumentReference(MacroArg),
    MacroCall(MacroCall<'s>),
}

impl From<SyntaxKind> for ParsedTokenKind<'static> {
    fn from(value: SyntaxKind) -> ParsedTokenKind<'static> {
        ParsedTokenKind::ResolvedToken(value)
    }
}
#[derive(Debug, Clone)]
pub(crate) struct Macro<'s> {
    pub head: TextSize,
    pub span: CtxSpan,
    pub body: Vec<ParsedToken<'s>>,
    pub arg_cnt: usize,
}

impl Macro<'_> {
    pub fn head_span(&self) -> CtxSpan {
        self.span.with_len(self.head)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct MacroCall<'s> {
    pub name: &'s str,
    pub arg_bindings: MacroArgs<'s>,
    /// The parentheses and the commas of the list that follows the name, in the order of the
    /// text and with their place in the file. Empty if no list follows.
    pub list: Vec<(SyntaxKind, TextRange)>,
}
