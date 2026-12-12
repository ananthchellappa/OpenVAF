use std::sync::Arc;

use diagnostics::PreprocessorDiagnostic;
use sourcemap::{CtxSpan, SourceMap};
use text_size::TextSize;
use vfs::{FileId, FileReadError, VfsPath};

use crate::processor::Processor;
// use tracing::trace_span;

pub mod diagnostics;
mod directives;
mod grammar;
mod parser;
mod processor;
pub mod sourcemap;

mod scoped_arc_arena;
#[cfg(test)]
#[rustfmt::skip]
mod tests;

type Text = Arc<str>;
type ScopedTextArea = scoped_arc_arena::ScopedArea<Text>;
type Diagnostics = Vec<PreprocessorDiagnostic>;

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct Preprocess {
    pub ts: Arc<Vec<Token>>,
    pub sm: Arc<SourceMap>,
    pub diagnostics: Arc<Diagnostics>,
    /// The `` `default_transition `` directives in the order of the text: where the text
    /// that `ts` makes goes on behind the directive (its length up to there), and the
    /// bits of its transition time. Read them with [`Preprocess::default_transition`].
    pub default_transitions: Arc<Vec<(TextSize, u64)>>,
}

impl Preprocess {
    /// The transition time of the `` `default_transition `` directive that precedes
    /// `offset`, an offset into the text that the tokens make (that of the syntax tree):
    /// "the default rise and fall times for a transition filter are derived from the
    /// transition_time value of the directive which immediately precedes the transition
    /// filter" (Verilog-AMS 2023, 10.3). `None` if there is no directive in front of it:
    /// "transition_time is controlled by the simulator".
    pub fn default_transition(&self, offset: TextSize) -> Option<f64> {
        let preceding = self.default_transitions.iter().take_while(|(at, _)| *at <= offset);
        preceding.last().map(|(_, bits)| f64::from_bits(*bits))
    }
}

/// # Panics
/// This function panics if called multiple times in the same OpenVAF session
pub fn preprocess(sources: &dyn SourceProvider, file: FileId) -> Preprocess {
    // let span = trace_span!("preprocessor", main_file = display(sources.file_path(file)));
    // let _scope = span.enter();

    let storage = ScopedTextArea::new();
    let mut default_transitions = Vec::new();
    let (ts, diagnostics, sm) = match Processor::new(&storage, file, sources) {
        Ok(mut processor) => {
            let (ts, diagnostics) = processor.run(file);
            // the length of the text in front of each directive
            let mut tokens = ts.iter();
            let (mut read, mut offset) = (0, TextSize::from(0));
            for &(pos, time) in &processor.default_transitions {
                offset += tokens
                    .by_ref()
                    .take(pos - read)
                    .map(|it| it.span.range.len())
                    .sum::<TextSize>();
                read = pos;
                default_transitions.push((offset, time.to_bits()));
            }
            (ts, diagnostics, processor.source_map)
        }
        Err(FileReadError::Io(error)) => (
            vec![],
            vec![PreprocessorDiagnostic::FileNotFound {
                file: sources.file_path(file).to_string(),
                error,
                span: None,
            }],
            SourceMap::new(file, 0.into()),
        ),
        Err(FileReadError::InvalidTextFormat(err)) => (
            vec![],
            vec![PreprocessorDiagnostic::InvalidTextFormat {
                file: sources.file_path(file),
                span: None,
                err,
            }],
            SourceMap::new(file, 0.into()),
        ),
    };

    Preprocess {
        ts: Arc::new(ts),
        diagnostics: Arc::new(diagnostics),
        sm: Arc::new(sm),
        default_transitions: Arc::new(default_transitions),
    }
}

pub trait SourceProvider {
    fn include_dirs(&self, root_file: FileId) -> Arc<[VfsPath]>;
    fn macro_flags(&self, file_root: FileId) -> Arc<[Arc<str>]>;

    fn file_text(&self, file: FileId) -> Result<Arc<str>, FileReadError>;
    fn file_path(&self, file: FileId) -> VfsPath;
    fn file_id(&self, path: VfsPath) -> FileId;
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Token {
    pub span: CtxSpan,
    pub kind: tokens::parser::SyntaxKind,
}
