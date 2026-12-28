use std::cell::Cell;
use std::fmt::Display;
use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use codespan_reporting::diagnostic::Severity;
use codespan_reporting::files::Files;
pub use codespan_reporting::term::termcolor::{Ansi, Buffer, ColorChoice, NoColor};
use codespan_reporting::term::termcolor::{
    BufferedStandardStream, ColorSpec, StandardStream, WriteColor,
};
use codespan_reporting::term::{
    emit_to_write_style, Chars, Config, DisplayStyle, Styles, StylesWriter,
};
use vfs::VfsPath;

use crate::diagnostics::{Diagnostic, LabelStyle, Report};
use crate::{BaseDB, FileId};

/// The errors of a compilation that are printed in full, with the lines of the source
/// that they mark. Every diagnostic behind them is printed in its short form, one line
/// with its first place: thousands of errors on one long line would print that line
/// thousands of times.
const MAX_FULL_ERRORS: usize = 100;

/// The labels with one style and one message that a diagnostic shows. One that marks a
/// place for each repetition (each further declaration of a net) shows the first of them
/// and says how many more there are.
const MAX_LABELS: usize = 10;

/// The bytes of a line of the source, without its end, that a diagnostic shows. A
/// machine-made source can have a line of megabytes: a diagnostic whose full form would
/// show a longer line is printed without the lines of the source, with a note of that
/// line's length.
const MAX_LINE_BYTES: usize = 4096;

pub trait DiagnosticSink {
    fn add_report(&mut self, report: Report);
    fn add_diagnostic(&mut self, diagnostic: &dyn Diagnostic, root_file: FileId, db: &dyn BaseDB) {
        if let Some(report) = diagnostic.to_report(root_file, db) {
            self.add_report(report)
        }
    }
    fn add_diagnostics<'a>(
        &mut self,
        diagnostics: impl IntoIterator<Item = &'a (impl Diagnostic + 'a)>,
        root_file: FileId,
        db: &dyn BaseDB,
    ) {
        diagnostics
            .into_iter()
            .for_each(|diagnostic| self.add_diagnostic(diagnostic, root_file, db))
    }
}

/// The place whose column was counted last: its file, its line, the byte up to which
/// the line was counted, and the characters in front of that byte
type LastColumn = Cell<Option<(FileId, usize, usize, usize)>>;

struct FileSrc<'a> {
    db: &'a dyn BaseDB,
    anon_paths: bool,
    /// Kept by the sink, see `column_number`
    last_column: &'a LastColumn,
}

impl<'a> Files<'_> for FileSrc<'a> {
    type FileId = FileId;

    type Name = VfsPath;

    type Source = Arc<str>;

    fn name(&self, id: FileId) -> Result<Self::Name, codespan_reporting::files::Error> {
        let mut path = self.db.file_path(id);
        if self.anon_paths {
            path = VfsPath::new_virtual_path(format!("/{}", path.name().unwrap()))
        }

        Ok(path)
    }

    fn source(&self, id: Self::FileId) -> Result<Self::Source, codespan_reporting::files::Error> {
        match self.db.file_text(id) {
            Ok(src) => Ok(src),
            Err(_) => {
                let vfs = self.db.vfs().read();
                let contents = Arc::from(vfs.file_contents_unchecked(id));
                Ok(contents)
            }
        }
    }

    fn line_index(
        &self,
        file: Self::FileId,
        byte_index: usize,
    ) -> Result<usize, codespan_reporting::files::Error> {
        Ok(self.db.line(byte_index.try_into().unwrap(), file).into())
    }

    fn line_range(
        &self,
        file: Self::FileId,
        line_index: usize,
    ) -> Result<std::ops::Range<usize>, codespan_reporting::files::Error> {
        Ok(self.db.line_range(line_index.into(), file).into())
    }

    /// The column as the default counts it (`files::column_index`): the characters from
    /// the start of the line. A place on the line of the place that was asked for last,
    /// and not in front of it, is counted on from that one, so that the diagnostics of
    /// one line count the line once and not once each.
    fn column_number(
        &self,
        file: Self::FileId,
        line_index: usize,
        byte_index: usize,
    ) -> Result<usize, codespan_reporting::files::Error> {
        let source = self.source(file)?;
        let line = self.line_range(file, line_index)?;
        let end = byte_index.min(line.end).min(source.len()).max(line.start);
        let (start, columns) = match self.last_column.get() {
            Some((last_file, last_line, byte, columns))
                if last_file == file && last_line == line_index && byte <= end =>
            {
                (byte, columns)
            }
            _ => (line.start, 0),
        };
        let columns =
            columns + (start..end).filter(|byte| source.is_char_boundary(byte + 1)).count();
        self.last_column.set(Some((file, line_index, end, columns)));
        Ok(columns + 1)
    }
}

/// The colours of a standard stream of the compiler: those that the environment allows
/// (`TERM`, `NO_COLOR`) where `stream` is a terminal, and none where it is a file or a
/// pipe, which would get the escape codes as text. A reader that shows colours (a pager,
/// a log) asks for them with `CLICOLOR_FORCE`: set to anything but the empty text or
/// `0`, it gives the colours on every stream, whatever `TERM` says, unless `NO_COLOR` is
/// set and not empty. That is asked here: the colour library does not ask `NO_COLOR`
/// where the colours are forced.
pub fn color_choice(stream: &impl IsTerminal) -> ColorChoice {
    let set = |name: &str| std::env::var_os(name).filter(|text| !text.is_empty());
    let forced = set("CLICOLOR_FORCE").is_some_and(|text| text != "0");
    if forced && set("NO_COLOR").is_none() {
        ColorChoice::Always
    } else if stream.is_terminal() {
        ColorChoice::Auto
    } else {
        ColorChoice::Never
    }
}

/// Set by the first write to stderr that fails, see [`QuietStderr`]
static STDERR_LOST: AtomicBool = AtomicBool::new(false);

/// Stderr for the messages of the compiler. A message that cannot be written, because
/// the reader of the pipe has left (`2>&1 | head -1`) or the device is full, is dropped,
/// and nothing more is written to stderr, by this stream or by another one: what was
/// written is the start of the messages. No write returns an error, so the compile goes
/// on and ends with the status that it has earned.
pub struct QuietStderr<W>(W);

impl QuietStderr<StandardStream> {
    /// Writes at once: for a line
    pub fn unbuffered() -> Self {
        QuietStderr(StandardStream::stderr(color_choice(&io::stderr())))
    }
}

impl QuietStderr<BufferedStandardStream> {
    /// Writes when it is flushed: a diagnostic as a whole
    fn buffered() -> Self {
        QuietStderr(BufferedStandardStream::stderr(color_choice(&io::stderr())))
    }
}

impl<W> QuietStderr<W> {
    /// Runs `write`, unless a write to stderr has failed before
    fn write_with(&mut self, write: impl FnOnce(&mut W) -> io::Result<()>) -> io::Result<()> {
        if !STDERR_LOST.load(Ordering::Relaxed) && write(&mut self.0).is_err() {
            STDERR_LOST.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}

impl<W: Write> Write for QuietStderr<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_with(|stderr| stderr.write_all(buf))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.write_with(|stderr| stderr.flush())
    }
}

impl<W: WriteColor> WriteColor for QuietStderr<W> {
    fn supports_color(&self) -> bool {
        self.0.supports_color()
    }

    fn set_color(&mut self, spec: &ColorSpec) -> io::Result<()> {
        self.write_with(|stderr| stderr.set_color(spec))
    }

    fn reset(&mut self) -> io::Result<()> {
        self.write_with(|stderr| stderr.reset())
    }

    fn is_synchronous(&self) -> bool {
        self.0.is_synchronous()
    }
}

pub struct ConsoleSink<'a> {
    warning_cnt: usize,
    error_cnt: usize,
    config: Config,
    /// `config` with the short form, for the diagnostics behind [`MAX_FULL_ERRORS`] errors
    short_config: Config,
    styles: Styles,
    db: &'a dyn BaseDB,
    dst: Box<dyn WriteColor + 'a>,
    anon_paths: bool,
    last_column: LastColumn,
}

impl<'a> ConsoleSink<'a> {
    /// The sink that prints to stderr. A diagnostic is written as a whole when it is
    /// complete, not a character at a time. One that cannot be written is dropped, see
    /// [`QuietStderr`]; it is counted all the same.
    pub fn new(db: &'a dyn BaseDB) -> ConsoleSink<'a> {
        ConsoleSink::new_with(db, Box::new(QuietStderr::buffered()))
    }

    pub fn buffer(db: &'a dyn BaseDB, buffer: &'a mut Buffer) -> ConsoleSink<'a> {
        ConsoleSink::new_with(db, Box::new(buffer))
    }

    pub fn summary(&mut self, target_name: &impl Display) -> bool {
        if self.error_cnt != 0 {
            let warn = if self.warning_cnt != 0 {
                format!("; {} warning emitted", self.warning_cnt)
            } else {
                String::new()
            };
            let message = format!(
                "could not compile `{}` due to {} previous errors{}",
                target_name, self.error_cnt, warn
            );

            if self.error_cnt > MAX_FULL_ERRORS {
                // a short diagnostic has no empty line behind it, as a full one has
                writeln!(self.dst).expect("Span emitting should never fail");
            }
            self.print_simple_message(Severity::Error, message);
            return true;
        }

        if self.warning_cnt != 0 {
            let message = format!("`{}` generated {} warning", target_name, self.warning_cnt);
            self.print_simple_message(Severity::Warning, message);
            self.warning_cnt = 0;
        }

        false
    }

    pub fn print_simple_message(&mut self, severity: Severity, msg: String) {
        let mut writer = StylesWriter::new(&mut *self.dst, &self.styles);
        emit_to_write_style(
            &mut writer,
            &self.config,
            &FileSrc { db: self.db, anon_paths: self.anon_paths, last_column: &self.last_column },
            &Report::new(severity).with_message(msg),
        )
        .expect("Span emitting should never fail");
        self.dst.flush().expect("Span emitting should never fail");
    }

    pub fn new_with(db: &'a dyn BaseDB, dst: Box<dyn WriteColor + 'a>) -> ConsoleSink<'a> {
        // codespan-reporting 0.13 moved styling out of `Config` into a separate
        // `Styles` value applied via `StylesWriter`.
        let config = Config { chars: Chars::ascii(), ..Config::default() };
        let short_config = Config { display_style: DisplayStyle::Short, ..config.clone() };
        let mut styles = Styles::default();
        styles.header_error.set_intense(false);
        styles.header_warning.set_intense(false);
        styles.header_help.set_intense(false);
        styles.header_bug.set_intense(false);
        styles.header_note.set_intense(false);

        styles.note_bullet.set_bold(true).set_intense(true);
        styles.line_number.set_bold(true).set_intense(true);
        styles.source_border.set_bold(true).set_intense(true);
        styles.primary_label_bug.set_bold(true);
        styles.primary_label_note.set_bold(true);
        styles.primary_label_help.set_bold(true);
        styles.primary_label_error.set_bold(true);
        styles.primary_label_warning.set_bold(true);
        styles.secondary_label.set_bold(true);

        ConsoleSink {
            warning_cnt: 0,
            error_cnt: 0,
            config,
            short_config,
            styles,
            db,
            dst,
            anon_paths: false,
            last_column: Cell::new(None),
        }
    }

    /// only print the filename instead of the full path, this is useful for UI tests where we do not want to expose the full path
    pub fn annonymize_paths(&mut self) {
        self.anon_paths = true;
    }
}

// impl Drop for ConsoleSink<'_>{
//     fn drop(&self){
//         match self.error_cnt{
//             0 => {
//                 match self.warning_cnt{
//                     0 => eprintln!("")
//                     warnings =>
//                 }
//             }
//         }
//         println!("finished with")
//     }
// }

/// Leaves `report` the first [`MAX_LABELS`] of the labels that have one style and one
/// message, with a note that says how many more of them there are
fn limit_labels(report: &mut Report) {
    if report.labels.len() <= MAX_LABELS {
        return;
    }
    // the styles and the messages of the labels, and how many labels have each
    let mut kinds: Vec<(LabelStyle, String, usize)> = Vec::new();
    report.labels.retain(|label| {
        let is_kind =
            |kind: &(LabelStyle, String, usize)| kind.0 == label.style && kind.1 == label.message;
        let kind = kinds.iter().position(is_kind).unwrap_or_else(|| {
            kinds.push((label.style, label.message.clone(), 0));
            kinds.len() - 1
        });
        kinds[kind].2 += 1;
        kinds[kind].2 <= MAX_LABELS
    });
    for (_, message, count) in kinds {
        if count > MAX_LABELS {
            report.notes.push(format!("'{message}': {} more not shown", count - MAX_LABELS))
        }
    }
}

/// Leaves `report` what its line in the short form shows: the message without a line
/// break, and one label as the primary one, which is the first primary one or else the
/// first one. The short form prints a line for each primary label, and a line without a
/// place where there is none.
fn one_line(report: &mut Report) {
    if report.message.contains('\n') {
        report.message = report.message.lines().map(str::trim_end).collect::<Vec<_>>().join(" ");
    }
    let first = report.labels.iter().position(|label| label.style == LabelStyle::Primary);
    if !report.labels.is_empty() {
        report.labels.swap(0, first.unwrap_or(0));
        report.labels.truncate(1);
        report.labels[0].style = LabelStyle::Primary;
    }
}

/// Takes the lines of the source out of `report` where its full form shows a line of
/// more than [`MAX_LINE_BYTES`] bytes. What is left is the message, behind it the place
/// that the short form names (that of the first primary label, or else of the first
/// label), and the notes, of which a last one names the line and its length. Of the
/// lines that a label reaches over the full form shows the first ones and the last ones,
/// as many as `config` says, and it shows a single line between two lines that it shows.
fn hide_long_line(files: &FileSrc<'_>, config: &Config, report: &mut Report) -> Option<()> {
    let mut shown = Vec::new();
    for label in &report.labels {
        let first = files.line_index(label.file_id, label.range.start).ok()?;
        let last = files.line_index(label.file_id, label.range.end).ok()?;
        let head = first..=last.min(first + config.start_context_lines);
        let tail = first.max(last.saturating_sub(config.end_context_lines))..=last;
        shown.extend(head.chain(tail).map(|line| (label.file_id, line)));
    }
    shown.sort_unstable();
    let between = |pair: &[(FileId, usize)]| {
        let ((file, line), next) = (pair[0], pair[1]);
        (next == (file, line + 2)).then_some((file, line + 1))
    };
    let between: Vec<_> = shown.windows(2).filter_map(between).collect();
    let (file, line, bytes) = shown.into_iter().chain(between).find_map(|(file, line)| {
        let range = files.line_range(file, line).ok()?;
        let bytes = files.source(file).ok()?[range].trim_end_matches(['\n', '\r']).len();
        (bytes > MAX_LINE_BYTES).then_some((file, line + 1, bytes))
    })?;
    let primary = report.labels.iter().find(|label| label.style == LabelStyle::Primary);
    let label = primary.or(report.labels.first())?;
    let place = files.location(label.file_id, label.range.start).ok()?;
    let (row, column) = (place.line_number, place.column_number);
    let (at, name) = (files.name(label.file_id).ok()?, files.name(file).ok()?);
    report.message = format!("{}\n --> {at}:{row}:{column}", report.message);
    report.notes.push(format!("the source is not shown: line {line} of {name} has {bytes} bytes"));
    report.labels.clear();
    Some(())
}

impl DiagnosticSink for ConsoleSink<'_> {
    fn add_report(&mut self, mut report: Report) {
        match report.severity {
            Severity::Error => {
                if self.error_cnt == MAX_FULL_ERRORS {
                    let message = format!(
                        "after {MAX_FULL_ERRORS} errors the further diagnostics are printed in \
                         their short form"
                    );
                    self.print_simple_message(Severity::Note, message);
                }
                self.error_cnt += 1
            }
            Severity::Warning => self.warning_cnt += 1,
            _ => (),
        }
        let files =
            FileSrc { db: self.db, anon_paths: self.anon_paths, last_column: &self.last_column };
        // this error and what follows it, where the errors in front of it are the full ones
        let short = self.error_cnt > MAX_FULL_ERRORS;
        let config = if short {
            one_line(&mut report);
            &self.short_config
        } else {
            limit_labels(&mut report);
            hide_long_line(&files, &self.config, &mut report);
            &self.config
        };
        let mut writer = StylesWriter::new(&mut *self.dst, &self.styles);
        emit_to_write_style(&mut writer, config, &files, &report)
            .expect("Span emitting should never fail");
        self.dst.flush().expect("Span emitting should never fail");
    }
}

pub fn print_all<'a>(
    diagnostics: impl IntoIterator<Item = &'a (impl Diagnostic + 'a)>,
    db: &dyn BaseDB,
    root_file: FileId,
) {
    ConsoleSink::new(db).add_diagnostics(diagnostics, root_file, db)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use codespan_reporting::files::{column_index, Files};
    use parking_lot::RwLock;

    use super::FileSrc;
    use crate::{BaseDatabase, FileId, Vfs, VfsStorage};

    #[salsa::database(BaseDatabase)]
    struct Db {
        storage: salsa::Storage<Db>,
        vfs: RwLock<Vfs>,
    }

    impl salsa::Database for Db {}

    impl VfsStorage for Db {
        fn vfs(&self) -> &RwLock<Vfs> {
            &self.vfs
        }
    }

    /// Lines of ASCII, with tabs, an empty one, one with characters of two, three and
    /// four bytes that ends with CRLF, and a last one without an end
    const FIRST: &str = "module m;\n\tu0 = 1;\t\tu1 = 1;\n\n/* \u{e9}\u{20ac}\u{1f600} */ x = \
                         \"\u{1f600}\u{e9}\"; y = 1;\r\nend";
    const SECOND: &str = "\u{20ac}\u{20ac} a\n\n\u{e9}";

    /// The column of each place of `order` (a file, a line and a byte) is the one that
    /// the default of `Files` counts from the start of the line
    fn check(files: &FileSrc, order: &[(FileId, usize, usize)]) {
        for &(file, line, byte) in order {
            let source = files.source(file).unwrap();
            let range = files.line_range(file, line).unwrap();
            let expected = column_index(&source, range, byte) + 1;
            let found = files.column_number(file, line, byte).unwrap();
            assert_eq!(found, expected, "{file:?}, line {line}, byte {byte}");
        }
    }

    /// The column of every byte of two files, those inside a character and the end of
    /// the file too: asked in rising, in falling and in mixed order, with the two files
    /// in turn, and with every line for every byte (the column is cut to the line)
    #[test]
    fn column_number_as_the_default() {
        let mut vfs = Vfs::default();
        let first = vfs.add_virt_file("/first.va", FIRST.to_owned().into());
        let second = vfs.add_virt_file("/second.va", SECOND.to_owned().into());
        let db = Db { storage: salsa::Storage::default(), vfs: RwLock::new(vfs) };
        let last_column = Cell::new(None);
        let files = FileSrc { db: &db, anon_paths: false, last_column: &last_column };

        let places = |file, text: &str| -> Vec<(FileId, usize, usize)> {
            (0..=text.len())
                .map(|byte| (file, files.line_index(file, byte).unwrap(), byte))
                .collect()
        };
        let (in_first, in_second) = (places(first, FIRST), places(second, SECOND));
        assert_eq!(in_first.last().unwrap().1, 4);
        assert_eq!(in_second.last().unwrap().1, 2);

        let rising: Vec<_> = in_first.iter().chain(&in_second).copied().collect();
        check(&files, &rising);
        let falling: Vec<_> = rising.iter().rev().copied().collect();
        check(&files, &falling);
        // each place twice, and steps back and forth
        for (stride, repeat) in [(1, 2), (2, 1), (3, 1), (7, 2), (13, 1)] {
            let mixed: Vec<_> = (0..rising.len() * stride)
                .flat_map(|i| std::iter::repeat(rising[i * stride % rising.len()]).take(repeat))
                .collect();
            check(&files, &mixed);
        }
        // the two files in turn
        let in_turn: Vec<_> =
            in_first.iter().zip(in_second.iter().cycle()).flat_map(|(a, b)| [*a, *b]).collect();
        check(&files, &in_turn);
        // every byte with every line, rising and falling
        let lines: Vec<_> = (0..=4)
            .flat_map(|line| (0..=FIRST.len()).map(move |byte| (first, line, byte)))
            .collect();
        check(&files, &lines);
        let lines: Vec<_> = lines.into_iter().rev().collect();
        check(&files, &lines);
    }
}
