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

/// Under a limit of the address space (`ulimit -v`) mimalloc is told to reserve no
/// address space ahead: the variable `MIMALLOC_ARENA_RESERVE` gets the value `0` in the
/// environment of this process, unless the user has set it. With its first allocation
/// mimalloc reserves a gibibyte, or 128 MiB where the gibibyte does not fit. That counts
/// in full against the limit, and under some limits what was left was too little for
/// LLVM, which allocates elsewhere: a model that compiled under 600 MiB got no library
/// under 1,200 MiB.
///
/// mimalloc reads its options once, when it starts: in a function of `.init_array` of
/// its own, or with the first allocation of the program where that is earlier. Both are
/// before `main`. By the source of mimalloc, which was read, that function has no
/// priority where gcc has compiled mimalloc and the priority 101 where clang has; only
/// the build by gcc was run. So this function stands in `.init_array` with a priority
/// below 101, calls the C library only and allocates nothing: an allocation of Rust
/// here would start mimalloc before the variable is set. glibc hands such a function
/// the arguments of `main` and the environment. A function in `.preinit_array` did not
/// do it: its variable was not in the environment afterwards.
///
/// mimalloc finds its variables under any spelling of their names in small and capital
/// letters, so a setting of the user is looked for in the same way: beside
/// `mimalloc_arena_reserve=1GiB` nothing is set.
///
/// The linker that the compiler starts inherits the variable.
///
/// For Linux with glibc, as the rule for the arenas.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
unsafe extern "C" fn no_reserve_under_a_limit(
    _argc: libc::c_int,
    _argv: *const *const libc::c_char,
    mut environment: *const *const libc::c_char,
) {
    const NAME: &[u8] = b"MIMALLOC_ARENA_RESERVE\0";
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if libc::getrlimit(libc::RLIMIT_AS, &mut limit) != 0 || limit.rlim_cur == libc::RLIM_INFINITY {
        return;
    }
    while !environment.is_null() && !(*environment).is_null() {
        let variable = *environment;
        let named = libc::strncasecmp(variable, NAME.as_ptr().cast(), NAME.len() - 1) == 0;
        if named && *variable.add(NAME.len() - 1) == b'=' as libc::c_char {
            return;
        }
        environment = environment.add(1);
    }
    libc::setenv(NAME.as_ptr().cast(), b"0\0".as_ptr().cast(), 0);
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[used]
#[link_section = ".init_array.00090"]
static NO_RESERVE_UNDER_A_LIMIT: unsafe extern "C" fn(
    libc::c_int,
    *const *const libc::c_char,
    *const *const libc::c_char,
) = no_reserve_under_a_limit;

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
