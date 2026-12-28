//! The object files of a link that fails are removed.
//!
//! The compiler writes the code of a library into object files beside it (`m.o1` to
//! `m.o4` and `m.o` for the one module of `m.osdi`, four more for each further module),
//! has the linker of the system make the library of them, and removes them. Where the
//! link failed they stayed: an error, and files of the compiler that nothing removes.
//!
//! A link is made to fail in three ways that do not depend on the machine:
//!
//! - a folder has the name of the library, so the linker cannot write it. The library
//!   is not named with `-o` then, which refuses a folder: it goes beside the source.
//!   On Linux the linker writes under another name beside the library
//!   (`library_place.rs`): there the link is made, and it is the compiler that cannot
//!   give the library its name;
//! - the linker gets one more input file, which is not there: the words of
//!   `OPENVAF_LDFLAGS` are added to its command;
//! - the linker cannot be started: the compiler looks for it in the folders of `PATH`,
//!   which is an empty folder here (on Unix; the linker of Visual Studio is found
//!   without `PATH`).
//!
//! In the first two the linker runs and ends with an error, which the compiler passes
//! on (but for the folder on Linux, which is an error of the compiler). The status and
//! the messages of the compiler are what they were.
//!
//! The compiler is run as a process of its own, each run in a folder of its own: what
//! is in it afterwards beside the source is what the run left.
//!
//! The words of a linker that ends with an error are messages of the compiler. Where
//! they cannot be written (the reader of the pipe has left, the device is full) the
//! link has failed all the same: the status is the same, and no object file is left.

use std::fs::File;
use std::path::PathBuf;
use std::process::Command;

/// An input file of the linker that is not there. The name has no folder (the compiler
/// runs in the folder of the run) and no blank (blanks part the words of
/// `OPENVAF_LDFLAGS`).
const MISSING: &str = "missing_object.o";

/// What becomes of the link
#[derive(Clone, Copy, Debug, PartialEq)]
enum Link {
    /// It is made
    Made,
    /// The linker cannot write the library: a folder has its name
    Blocked,
    /// The linker does not find one of its input files
    Missing,
    /// The linker cannot be started
    #[cfg(unix)]
    NotStarted,
}

/// The ways in which a link fails
#[cfg(unix)]
const FAILURES: &[Link] = &[Link::Blocked, Link::Missing, Link::NotStarted];
#[cfg(not(unix))]
const FAILURES: &[Link] = &[Link::Blocked, Link::Missing];

/// Where the messages of a run go
#[derive(Clone, Copy, Debug, PartialEq)]
enum Messages {
    /// To the test, which reads them
    Read,
    /// Into a pipe whose reader has left before the compiler starts
    Closed,
    /// To a device that is full: every write fails
    #[cfg(target_os = "linux")]
    Full,
}

/// The ways in which the messages cannot be written
#[cfg(target_os = "linux")]
const LOST: &[Messages] = &[Messages::Closed, Messages::Full];
#[cfg(not(target_os = "linux"))]
const LOST: &[Messages] = &[Messages::Closed];

/// The options of a run. The library is `m.osdi` in the folder of the run.
const DEFAULT: &[&str] = &[];
/// With the variables that are kept from one evaluation to the next
const HIDDEN_STATE: &[&str] = &["-s"];
const NOT_OPTIMISED: &[&str] = &["-O", "0"];
/// The library goes to a cache, which is the folder of the run, under a name that the
/// compiler makes
const CACHE: &[&str] = &["--batch", "--cache-dir", "."];

/// What a run of the compiler gave
struct Outcome {
    /// `None`: the system stopped the compiler
    code: Option<i32>,
    /// Its messages, without colours
    messages: String,
    /// What is in the folder of the run beside the source, without the folder that has
    /// the name of the library and the empty folder of `PATH`, and without the files
    /// that were there before the run and still are, with their text
    left: Vec<String>,
}

/// A source with the `count` modules `r0`, `r1`, …
fn modules(count: usize) -> String {
    let modules: String = (0..count)
        .map(|k| {
            format!(
                "module r{k}(a, b);\ninout a, b;\nelectrical a, b;\nparameter real g = {k}.5;\n\
                 analog I(a, b) <+ g * V(a, b);\nendmodule\n"
            )
        })
        .collect();
    format!("`include \"disciplines.vams\"\n{modules}")
}

/// Runs the compiler with `args` on `text` as `m.va` in the new folder `name`, which is
/// removed afterwards
fn compile(name: &str, text: &str, link: Link, args: &[&str], workers: u32) -> Outcome {
    run(name, text, link, args, workers, Messages::Read, &[]).0
}

/// Runs the compiler as [`compile`] does. Its messages go where `messages` says: only
/// those that the test reads are in the outcome. Each of `others` is a file that is in
/// the folder before the run, with its text. Returns the outcome and the names of those
/// of `others` that are not there after the run, or not with their text.
fn run(
    name: &str,
    text: &str,
    link: Link,
    args: &[&str],
    workers: u32,
    messages: Messages,
    others: &[(&str, &str)],
) -> (Outcome, Vec<String>) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("failed_link").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("m.va"), text).unwrap();
    for (file, text) in others {
        std::fs::write(dir.join(file), text).unwrap();
    }

    let mut compiler = Command::new(env!("CARGO_BIN_EXE_openvaf-r"));
    compiler.current_dir(&dir).args(args);
    compiler.env("NO_COLOR", "1").env("RAYON_NUM_THREADS", workers.to_string());
    let blocked = dir.join("m.osdi");
    let empty = dir.join("empty");
    if link != Link::Blocked && !args.contains(&"--batch") {
        compiler.args(["-o", "m.osdi"]);
    }
    match link {
        Link::Made => (),
        Link::Blocked => std::fs::create_dir(&blocked).unwrap(),
        Link::Missing => {
            // behind the words that the environment of the tests may have
            let flags = std::env::var("OPENVAF_LDFLAGS").unwrap_or_default();
            compiler.env("OPENVAF_LDFLAGS", format!("{flags} {MISSING}"));
        }
        #[cfg(unix)]
        Link::NotStarted => {
            std::fs::create_dir(&empty).unwrap();
            compiler.env("PATH", &empty);
        }
    }
    match messages {
        Messages::Read => (),
        Messages::Closed => {
            // the reader is dropped here
            compiler.stderr(std::io::pipe().unwrap().1);
        }
        #[cfg(target_os = "linux")]
        Messages::Full => {
            compiler.stderr(File::options().write(true).open("/dev/full").unwrap());
        }
    }
    let output = compiler.arg("m.va").output().unwrap();

    if link == Link::Blocked {
        // still a folder, with nothing in it
        std::fs::remove_dir(&blocked).unwrap();
    }
    let _ = std::fs::remove_dir(&empty);
    let as_before = |file: &str| {
        let text = others.iter().find(|(other, _)| *other == file).map(|(_, text)| *text);
        text.is_some() && std::fs::read_to_string(dir.join(file)).ok().as_deref() == text
    };
    let gone = others.iter().filter(|(file, _)| !as_before(file));
    let gone: Vec<String> = gone.map(|(file, _)| (*file).to_owned()).collect();
    let mut left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|file| file != "m.va" && !as_before(file))
        .collect();
    left.sort();
    std::fs::remove_dir_all(&dir).unwrap();
    let outcome = Outcome {
        code: output.status.code(),
        messages: String::from_utf8_lossy(&output.stderr).into_owned(),
        left,
    };
    (outcome, gone)
}

/// The link of `count` modules fails as `link` says: the compiler ends with the status
/// of an error that is not one of the source and with the messages of a link that
/// fails, and leaves nothing, no object file and no library
fn fails(name: &str, count: usize, link: Link, args: &[&str], workers: u32) {
    let name = format!("{name}_{link:?}");
    let Outcome { code, messages, left } = compile(&name, &modules(count), link, args, workers);
    assert_eq!(code, Some(1), "{name}: {messages}");
    let said = match link {
        Link::Made => unreachable!(),
        // the linker has written under another name, which the compiler cannot change
        // to that of the library
        Link::Blocked if cfg!(target_os = "linux") => {
            messages.contains("error: the library m.osdi cannot be written: ")
                && !messages.contains("linking failed")
        }
        // the words of the linker and then those of the compiler
        Link::Blocked | Link::Missing => {
            let named = messages.find(if link == Link::Blocked { "m.osdi" } else { MISSING });
            let own = messages.find("error: linking failed (see linker output for details)\n");
            named.is_some() && named < own
        }
        #[cfg(unix)]
        Link::NotStarted => messages.contains("error: linker not found: "),
    };
    assert!(said, "{name}: {messages}");
    assert!(messages.ends_with("error: failed to compile m.va\n"), "{name}: {messages}");
    assert!(!messages.contains("panicked"), "{name}: {messages}");
    assert_eq!(left, [""; 0], "{name}: {messages}");
}

#[test]
fn linker_that_cannot_write_the_library_leaves_no_object_file() {
    fails("one", 1, Link::Blocked, DEFAULT, 2);
}

#[test]
fn linker_that_misses_an_input_file_leaves_no_object_file() {
    fails("one", 1, Link::Missing, DEFAULT, 2);
}

#[cfg(unix)]
#[test]
fn linker_that_cannot_be_started_leaves_no_object_file() {
    fails("one", 1, Link::NotStarted, DEFAULT, 2);
}

/// Nine object files, with `-s` and without optimisation
#[test]
fn failed_link_of_two_modules_leaves_no_object_file() {
    for &link in FAILURES {
        fails("two_s", 2, link, HIDDEN_STATE, 2);
        fails("two_o0", 2, link, NOT_OPTIMISED, 2);
    }
}

/// The object files of a library for the cache are in the folder of the cache. The name
/// of the library there is made by the compiler: no folder is given it here.
#[test]
fn failed_link_into_the_cache_leaves_no_object_file() {
    for &link in FAILURES {
        if link != Link::Blocked {
            fails("cache", 1, link, CACHE, 2);
        }
    }
}

/// The messages of a link that fails cannot be written: the reader of their pipe has
/// left before the compiler starts, or the device is full. The link has failed all the
/// same: status 1, and nothing is left. The words of the linker were written by a call
/// that ends the compiler where it cannot write: status 101, and the object files
/// stayed.
#[test]
fn failed_link_whose_messages_cannot_be_written_leaves_no_object_file() {
    let mut wrong = Vec::new();
    for &link in FAILURES {
        for &messages in LOST {
            for (name, count, args) in [("one", 1, DEFAULT), ("two_s", 2, HIDDEN_STATE)] {
                let name = format!("lost_{name}_{link:?}_{messages:?}");
                let (found, _) = run(&name, &modules(count), link, args, 2, messages, &[]);
                if found.code != Some(1) || !found.left.is_empty() {
                    wrong.push(format!("{name}: status {:?}, left {:?}", found.code, found.left));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The guard: a failed link removes the object files of the compile, `m.o` and `m.o1`
/// to `m.o4` for one module, and no other file. Files with names like theirs stay as
/// they are. So does a library of an earlier compile where the linker cannot be
/// started; a linker that runs and fails may remove the file that it did not make
/// (GNU ld does).
#[test]
fn failed_link_leaves_other_files_alone() {
    let others =
        [("m.o0", "a"), ("m.o5", "b"), ("m.obj", "c"), ("other.o1", "d"), ("m.osdi.o1", "e")];
    for &link in FAILURES {
        let name = format!("others_{link:?}");
        let (found, gone) = run(&name, &modules(1), link, DEFAULT, 2, Messages::Read, &others);
        assert_eq!(found.code, Some(1), "{name}: {}", found.messages);
        assert_eq!(gone, [""; 0], "{name}: {}", found.messages);
        assert_eq!(found.left, [""; 0], "{name}: {}", found.messages);
    }
    #[cfg(unix)]
    {
        let earlier = [("m.osdi", "the library of an earlier compile")];
        let (found, gone) =
            run("earlier", &modules(1), Link::NotStarted, DEFAULT, 2, Messages::Read, &earlier);
        assert_eq!(found.code, Some(1), "earlier: {}", found.messages);
        assert_eq!(gone, [""; 0], "earlier: {}", found.messages);
        assert_eq!(found.left, [""; 0], "earlier: {}", found.messages);
    }
}

/// The guard: a link that is made leaves the library and nothing else
#[test]
fn link_that_is_made_leaves_the_library_alone() {
    let runs = [("one", 1, DEFAULT), ("two_s", 2, HIDDEN_STATE), ("two_o0", 2, NOT_OPTIMISED)];
    for (name, count, args) in runs {
        let name = format!("made_{name}");
        let Outcome { code, messages, left } = compile(&name, &modules(count), Link::Made, args, 2);
        assert_eq!(code, Some(0), "{name}: {messages}");
        assert_eq!(left, ["m.osdi"], "{name}: {messages}");
    }
    let Outcome { code, messages, left } = compile("made_cache", &modules(1), Link::Made, CACHE, 2);
    assert_eq!(code, Some(0), "made_cache: {messages}");
    assert!(matches!(&left[..], [library] if library.ends_with(".osdi")), "{left:?}: {messages}");
}

/// One, two and twenty modules (5, 9 and 81 object files), with `-s`, without, and
/// without optimisation, with one, two and twenty threads that write them
#[test]
fn failed_links_of_one_two_and_twenty_modules_leave_no_object_file() {
    if stdx::skip_slow_tests() {
        return;
    }
    let options = [("d", DEFAULT), ("s", HIDDEN_STATE), ("o0", NOT_OPTIMISED)];
    for &link in FAILURES {
        for count in [1, 2, 20] {
            for (option, args) in options {
                for workers in [1, 2, 20] {
                    fails(&format!("m{count}_{option}_w{workers}"), count, link, args, workers);
                }
            }
        }
    }
}

/// 801 object files
#[test]
fn failed_link_of_two_hundred_modules_leaves_no_object_file() {
    if stdx::skip_slow_tests() {
        return;
    }
    for &link in FAILURES {
        fails("m200", 200, link, DEFAULT, 2);
    }
}
