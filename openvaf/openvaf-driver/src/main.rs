use std::fmt::Display;
use std::io;
use std::process::exit;
use std::sync::Mutex;

use anyhow::{bail, Result};
use camino::Utf8PathBuf;
use clap::ArgMatches;
use cli_def::{main_command, INPUT};
use mimalloc::MiMalloc;
use openvaf::{compile, expand, CompilationDestination, CompilationTermination, Opts, QuietStderr};
// `println!` of stdx, not that of the standard library: a name that cannot be written is no
// panic
use stdx::println;
use termcolor::{Color, ColorSpec, WriteColor};

use crate::cli_def::{DUMP_JSON, PRINT_EXPANSION};
use crate::cli_process::matches_to_opts;

mod cli_def;
mod cli_process;
mod crash_report;

static ARGS: Mutex<Option<Opts>> = Mutex::new(None);
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

pub fn main() {
    let matches = main_command().get_matches();
    crash_report::install_panic_handler();
    let input: Utf8PathBuf = matches.get_one(INPUT).cloned().unwrap_or_else(Utf8PathBuf::new);
    let env = env_logger::Env::default().filter("OPENVAF_LOG").write_style("OPENVAF_LOG_STYLE");
    env_logger::Builder::new()
        .format_timestamp(None)
        .filter(Some("salsa"), log::LevelFilter::Off)
        .filter_level(log::LevelFilter::Off)
        .parse_env(env)
        .init();
    let status = match wrapped_main(matches) {
        Ok(err_code) => err_code,
        Err(err) => {
            // a line that cannot be written is dropped: no write to this stream is an error
            let mut stderr = QuietStderr::unbuffered();
            for cause in err.chain() {
                let _ = error_line(&mut stderr, cause);
            }
            let _ = error_line(&mut stderr, format_args!("failed to compile {input}"));
            // no library was written: a caller (make, a simulator) must not take this for
            // success. What is wrong with an instantiation is an error of the source.
            let of_the_source = err.chain().any(|cause| cause.is::<openvaf::InstantiationError>());
            if of_the_source {
                DATA_ERROR
            } else {
                FAILURE
            }
        }
    };
    exit(status_with_stdout(status));
}

/// The status of a run that would end with `status`, once it is known what became of the
/// dumps and lists on the standard output (see `stdx::stdout`). A reader that has left
/// (`| head -1`) has read what it wanted: that is no error. Any other write that failed
/// (the device is full) is: a line says so, and the status is [`FAILURE`] in place of 0.
pub fn status_with_stdout(status: i32) -> i32 {
    match stdx::stdout::failure() {
        Some((kind, reason)) if kind != io::ErrorKind::BrokenPipe => {
            let message = format!("cannot write to the standard output: {reason}");
            let _ = error_line(&mut QuietStderr::unbuffered(), message);
            if status == 0 {
                FAILURE
            } else {
                status
            }
        }
        _ => status,
    }
}

/// Writes the line `error: <message>`
fn error_line(stderr: &mut impl WriteColor, message: impl Display) -> io::Result<()> {
    stderr.set_color(ColorSpec::new().set_fg(Some(Color::Red)).set_bold(true))?;
    write!(stderr, "error")?;
    stderr.set_color(ColorSpec::new().set_bold(true))?;
    write!(stderr, ":")?;
    stderr.set_color(&ColorSpec::new())?;
    writeln!(stderr, " {message}")
}

/// Errors of the source (EX_DATAERR): those that are reported as diagnostics, and those of
/// an instantiation
pub const DATA_ERROR: i32 = 65;
/// Any other error
pub const FAILURE: i32 = 1;

fn wrapped_main(matches: ArgMatches) -> Result<i32> {
    let print_expansion = matches.get_flag(PRINT_EXPANSION);
    let dump_json_ = matches.get_flag(DUMP_JSON);
    let opts = matches_to_opts(matches)?;
    *ARGS.lock().unwrap() = Some(opts.clone());
    if print_expansion {
        let res = match expand(&opts)? {
            CompilationTermination::Compiled { .. } => 0,
            CompilationTermination::FatalDiagnostic => DATA_ERROR,
        };
        return Ok(res);
    }
    if dump_json_ {
        bail!("currently unimplemented");
        // let res = match dump_json(&opts)? {
        //     CompilationTermination::Compiled { .. } => 0,
        //     CompilationTermination::FatalDiagnostic => DATA_ERROR,
        // };
        // return Ok(res);
    }

    let res = match compile(&opts)? {
        CompilationTermination::Compiled { lib_file } => {
            if matches!(opts.output, CompilationDestination::Cache { .. }) {
                println!("{lib_file}");
            }
            0
        }
        CompilationTermination::FatalDiagnostic => DATA_ERROR,
    };

    Ok(res)
}
