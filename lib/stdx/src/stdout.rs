//! The standard output of a program that goes on when it cannot write there.
//!
//! [`print!`](crate::print) and [`println!`](crate::println) write what those of the
//! standard library write, which panic when the write fails. Here the first write that
//! fails is kept and nothing more is written: what was written is the start of the
//! output. The program asks for the [`failure`] when it ends. A reader that has left
//! (`| head -1`) has read what it wanted; a device that is full has lost output that
//! was asked for.

use std::fmt::Arguments;
use std::io::{self, ErrorKind, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The first write that failed: its kind, and what the system says of it
static FAILURE: Mutex<Option<(ErrorKind, String)>> = Mutex::new(None);

fn kept() -> MutexGuard<'static, Option<(ErrorKind, String)>> {
    // a thread that panics does not hold it
    FAILURE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `write`, which writes to the standard output, unless a write has failed before,
/// and keeps its failure. No other thread writes in between: the lock of the standard
/// output is held, which this thread may take again.
pub fn write_with(write: impl FnOnce() -> io::Result<()>) {
    let _one_writer = io::stdout().lock();
    let failed = kept().is_some();
    if !failed {
        if let Err(err) = write() {
            *kept() = Some((err.kind(), err.to_string()));
        }
    }
}

/// Writes `text`: what [`print!`](crate::print) and [`println!`](crate::println) call
pub fn print(text: Arguments<'_>) {
    write_with(|| io::stdout().write_fmt(text))
}

/// Writes what the standard output still holds and returns the first write that failed,
/// if one did: its kind, which is `BrokenPipe` where the reader has left, and what the
/// system says of it
pub fn failure() -> Option<(ErrorKind, String)> {
    write_with(|| io::stdout().flush());
    kept().clone()
}
