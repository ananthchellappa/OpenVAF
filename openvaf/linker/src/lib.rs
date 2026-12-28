use std::ffi::{OsStr, OsString};
use std::fs::{remove_file, File};
use std::io::Write;
use std::mem::take;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::{ascii, env, io};

use anyhow::{bail, Context, Result};
use camino::{Utf8Path, Utf8PathBuf};
use cc::windows_registry;
use target::spec::{LinkerFlavor, Target};

/// Get the LLVM prefix from environment variables.
/// Checks in order: LLVM 23.1, 22.1, 21.1, 20.1, 19.1, 18.1 (newest first).
fn get_llvm_prefix() -> Option<String> {
    env::var("LLVM_SYS_231_PREFIX")
        .or_else(|_| env::var("LLVM_SYS_221_PREFIX"))
        .or_else(|_| env::var("LLVM_SYS_211_PREFIX"))
        .or_else(|_| env::var("LLVM_SYS_201_PREFIX"))
        .or_else(|_| env::var("LLVM_SYS_191_PREFIX"))
        .or_else(|_| env::var("LLVM_SYS_181_PREFIX"))
        .ok()
}

/// Links the object files that `add_objects` names to `out_filename`. What a linker
/// that ends with an error has written goes to `linker_output`, in front of the error of
/// the link. Where it cannot be written there, the link has failed all the same.
///
/// What has the name `out_filename` is the linker's alone: a linker that ends without
/// an error has linked, whatever has the name then, and what a linker that failed has
/// written there stays. Every linker that cannot be started is "not found".
pub fn link(
    path: Option<Utf8PathBuf>,
    target: &Target,
    out_filename: &Utf8Path,
    linker_output: &mut dyn Write,
    add_objects: impl FnOnce(&mut dyn Linker),
) -> Result<()> {
    link_(path, target, out_filename, linker_output, add_objects, false)
}

/// Links as [`link`] does, to a new name: one that nothing has when the linker starts,
/// which the caller sees to. So what has the name `out_filename` afterwards is what
/// this linker has made, and two things can be told that [`link`] does not tell:
///
/// - A linker that ends without an error and has left nothing under the name has made
///   no library (`--version` is among its words, a program of the user stands in its
///   place): that is an error, behind what the linker has said.
/// - A linker that cannot be started is "not found" only where it was not found.
///
/// What a linker that failed has written under the name stays here too: the caller
/// removes it.
pub fn link_to_new_name(
    path: Option<Utf8PathBuf>,
    target: &Target,
    out_filename: &Utf8Path,
    linker_output: &mut dyn Write,
    add_objects: impl FnOnce(&mut dyn Linker),
) -> Result<()> {
    link_(path, target, out_filename, linker_output, add_objects, true)
}

/// What [`link`] does, and with `new_name` what [`link_to_new_name`] does
fn link_(
    path: Option<Utf8PathBuf>,
    target: &Target,
    out_filename: &Utf8Path,
    linker_output: &mut dyn Write,
    add_objects: impl FnOnce(&mut dyn Linker),
    new_name: bool,
) -> Result<()> {
    let mut linker = linker_with_args(path, target, out_filename, add_objects);

    let import_lib_path = out_filename.with_file_name("__openvaf__import.lib");
    if !target.options.import_lib.is_empty() {
        let mut file = File::create(&import_lib_path).context("failed to create importlib")?;
        file.write_all(target.options.import_lib).context("failed to write importlib")?;
        linker.add_object(&import_lib_path);
    }
    let res = exec_linker(linker.take_cmd(), out_filename);
    if !target.options.import_lib.is_empty() {
        remove_file(import_lib_path).context("failed to delete importlib")?;
    }
    match res {
        // under a new name a linker that has ended without an error and has left
        // nothing has not made its output
        Ok(prog) if !prog.status.success() || (new_name && !out_filename.exists()) => {
            let mut output = prog.stderr.clone();
            output.extend_from_slice(&prog.stdout);
            let escaped_output = escape_stdout_stderr_string(&output);
            let _ = writeln!(linker_output, "{}", escaped_output);
            if prog.status.success() {
                bail!("the linker ended without an error and made no library")
            }
            bail!("linking failed (see linker output for details)")
        }
        Ok(_) => Ok(()),
        // it was found: it may not be executed, the list of its arguments is too long
        Err(err) if new_name && err.kind() != io::ErrorKind::NotFound => {
            bail!("the linker cannot be started: {}", err)
        }
        Err(err) => bail!("linker not found: {}", err),
    }
}

fn escape_stdout_stderr_string(s: &[u8]) -> String {
    std::str::from_utf8(s).map(|s| s.to_owned()).unwrap_or_else(|_| {
        let mut x = "Non-UTF-8 output: ".to_string();
        x.extend(s.iter().flat_map(|&b| ascii::escape_default(b)).map(char::from));
        x
    })
}
/// Disables non-English messages from localized linkers.
/// Such messages may cause issues with text encoding on Windows (#35785)
/// and prevent inspection of linker output in case of errors, which we occasionally do.
/// This should be acceptable because other messages from rustc are in English anyway,
/// and may also be desirable to improve searchability of the linker diagnostics.
fn disable_localization(linker: &mut Command) {
    // No harm in setting both env vars simultaneously.
    // Unix-style linkers.
    linker.env("LC_ALL", "C");
    // MSVC's `link.exe`.
    linker.env("VSLANG", "1033");
}

/// Produce the linker command line containing linker path and arguments.
///
/// When comments in the function say "order-(in)dependent" they mean order-dependence between
/// options and libraries/object files. For example `--whole-archive` (order-dependent) applies
/// to specific libraries passed after it, and `-o` (output file, order-independent) applies
/// to the linking process as a whole.
/// Order-independent options may still override each other in order-dependent fashion,
/// e.g `--foo=yes --foo=no` may be equivalent to `--foo=no`.
fn linker_with_args<'a>(
    path: Option<Utf8PathBuf>,
    target: &'a Target,
    out_filename: &Utf8Path,
    add_objects: impl FnOnce(&mut dyn Linker),
) -> Box<dyn Linker + 'a> {
    let flavor = target.options.linker_flavor;
    let mut cmd = get_linker(path.map(|path| path.into_std_path_buf()), flavor, target);
    disable_localization(cmd.cmd());
    // This environment variable is pretty magical but is intended for
    // producing deterministic builds. This was first discovered to be used
    // by the `ar` tool as a way to control whether or not mtime entries in
    // the archive headers were set to zero or not. It appears that
    // eventually the linker got updated to do the same thing and now reads
    // this environment variable too in recent versions.
    cmd.cmd().env("ZERO_AR_DATE", "1");

    cmd.add_pre_link_args(target, flavor);

    add_objects(&mut *cmd);
    cmd.output_filename(out_filename);
    cmd.set_output_kind();

    cmd.add_post_link_args(target, flavor);

    cmd
}

//// The third parameter is for env vars, used on windows to set up the
//// path for MSVC to find its DLLs, and gcc to find its bundled
//// toolchain
fn get_linker<'a>(
    path: Option<PathBuf>,
    flavor: LinkerFlavor,
    target: &'a Target,
) -> Box<dyn Linker + 'a> {
    match flavor {
        LinkerFlavor::Msvc => {
            let msvc_tool = windows_registry::find_tool(&target.llvm_target, "link.exe");
            let path = match path {
                Some(path) => path,
                None => match msvc_tool {
                    Some(ref tool) => tool.path().to_owned(),
                    None => Path::new("link.exe").to_owned(),
                },
            };
            let mut cmd = Command::new(path);
            let mut new_path = Vec::new();
            // The compiler's sysroot often has some bundled tools, so add it to the
            // PATH for the child.
            let mut msvc_changed_path = false;
            if let Some(ref tool) = msvc_tool {
                cmd.args(tool.args());
                for (k, v) in tool.env() {
                    if k == "PATH" {
                        new_path.extend(env::split_paths(v));
                        msvc_changed_path = true;
                    } else {
                        cmd.env(k, v);
                    }
                }
            }

            if !msvc_changed_path {
                if let Some(path) = env::var_os("PATH") {
                    new_path.extend(env::split_paths(&path));
                }
            }
            cmd.env("PATH", env::join_paths(new_path).unwrap());
            Box::new(MsvcLinker { cmd }) as Box<dyn Linker>
        }
        LinkerFlavor::Ld | LinkerFlavor::Ld64 => {
            let path = path.unwrap_or_else(|| {
                if is_msys2_environment() {
                    "gcc".into()
                } else if cfg!(target_os = "macos") {
                    "clang".into()
                } else {
                    "ld".into()
                }
            });
            Box::new(LdLinker { cmd: Command::new(path), target }) as Box<dyn Linker>
        }
        LinkerFlavor::WasmLd => {
            let path = path.unwrap_or_else(find_wasm_ld);
            Box::new(WasmLdLinker { cmd: Command::new(path) }) as Box<dyn Linker>
        }
    }
}

/// The WebAssembly linker: `OPENVAF_WASM_LD`, else the Emscripten SDK's
/// `wasm-ld` (`$EMSDK/upstream/bin`), else `wasm-ld` on `PATH`.
fn find_wasm_ld() -> PathBuf {
    if let Some(path) = env::var_os("OPENVAF_WASM_LD") {
        return path.into();
    }
    if let Some(emsdk) = env::var_os("EMSDK") {
        let exe = if cfg!(windows) { "wasm-ld.exe" } else { "wasm-ld" };
        let path = Path::new(&emsdk).join("upstream").join("bin").join(exe);
        if path.exists() {
            return path;
        }
    }
    "wasm-ld".into()
}

fn is_msys2_environment() -> bool {
    env::var("MSYSTEM").is_ok()
}

fn exec_linker(mut cmd: std::process::Command, _out_filename: &Utf8Path) -> io::Result<Output> {
    match cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        #[allow(clippy::let_and_return)]
        Ok(child) => {
            let output = child.wait_with_output();
            // On Windows, under high I/O load, output buffers are sometimes not flushed,
            // even long after process exit, causing nasty, non-reproducible output bugs.
            //
            // File::sync_all() calls FlushFileBuffers() down the line, which solves the problem.
            //
            // А full writeup of the original Chrome bug can be found at
            // randomascii.wordpress.com/2018/02/25/compiler-bug-linker-bug-windows-kernel-bug/amp

            #[cfg(windows)]
            if let Ok(of) = std::fs::OpenOptions::new().write(true).open(_out_filename) {
                of.sync_all()?;
            }

            output
        }
        // Err(ref e) if command_line_too_big(e) => {},
        Err(e) => Err(e),
    }
}

/// Linker abstraction used by `link` to build up the command to invoke a
/// linker.
///
/// This trait is the total list of requirements needed by `back::link` and
/// represents the meaning of each option being passed down. This trait is then
/// used to dispatch on whether a GNU-like linker (generally `ld.exe`) or an
/// MSVC linker (e.g., `link.exe`) is being used.
pub trait Linker {
    fn cmd(&mut self) -> &mut Command;
    fn output_filename(&mut self, path: &Utf8Path);
    fn add_object(&mut self, path: &Utf8Path);
    fn set_output_kind(&mut self);
}

impl dyn Linker + '_ {
    // pub fn arg(&mut self, arg: impl AsRef<OsStr>) {
    //     self.cmd().arg(arg);
    // }

    pub fn args<I: AsRef<OsStr>>(&mut self, args: impl IntoIterator<Item = I>) {
        self.cmd().args(args);
    }

    /// Add arbitrary "pre-link" args defined by the target spec or from command line.
    pub fn add_pre_link_args(&mut self, target: &Target, flavor: LinkerFlavor) {
        if let Some(args) = target.options.pre_link_args.get(&flavor) {
            self.args(args);
        }
    }

    pub fn add_post_link_args(&mut self, target: &Target, flavor: LinkerFlavor) {
        if let Some(args) = target.options.post_link_args.get(&flavor) {
            self.args(args);
        }
        if let Ok(flags) = std::env::var("OPENVAF_LDFLAGS") {
            let flags = flags.split(' ').filter(|flag| !flag.is_empty());
            self.args(flags)
        }
    }

    pub fn take_cmd(&mut self) -> std::process::Command {
        let cmd = self.cmd();
        let mut res = std::process::Command::new(cmd.command.as_os_str());
        res.args(cmd.args.iter()).envs(take(&mut cmd.env));
        res
    }
}

pub struct LdLinker<'a> {
    cmd: Command,
    target: &'a Target,
}

impl<'a> LdLinker<'a> {
    /// Passes an argument directly to the linker.
    ///
    /// When the linker is not ld-like such as when using a compiler as a linker, the argument is
    /// prepended by `-Wl,`.
    fn linker_arg(&mut self, arg: &str) -> &mut Self {
        self.cmd.arg(arg);
        self
    }

    fn build_dylib(&mut self) {
        // On mac we need to tell the linker to let this library be rpathed
        if self.target.options.is_like_osx {
            self.linker_arg("-dynamiclib");
            // clang automatically handles -lSystem
        } else {
            self.linker_arg("-shared");
        }
    }
}

impl<'a> Linker for LdLinker<'a> {
    fn cmd(&mut self) -> &mut Command {
        &mut self.cmd
    }

    fn output_filename(&mut self, path: &Utf8Path) {
        self.cmd.arg("-o").arg(path.as_str());
    }

    fn add_object(&mut self, path: &Utf8Path) {
        self.cmd.arg(path.as_str());
    }

    fn set_output_kind(&mut self) {
        self.build_dylib();
    }
}

pub struct WasmLdLinker {
    cmd: Command,
}

impl Linker for WasmLdLinker {
    fn cmd(&mut self) -> &mut Command {
        &mut self.cmd
    }

    fn output_filename(&mut self, path: &Utf8Path) {
        self.cmd.arg("-o").arg(path.as_str());
    }

    fn add_object(&mut self, path: &Utf8Path) {
        self.cmd.arg(path.as_str());
    }

    // -shared is part of the target's pre-link args
    fn set_output_kind(&mut self) {}
}

pub struct MsvcLinker {
    cmd: Command,
}

impl Linker for MsvcLinker {
    fn cmd(&mut self) -> &mut Command {
        // let mut arg: OsString = "/IMPLIB:".into();
        // arg.push(out_filename.with_extension("dll.lib"));
        // self.cmd.arg(arg);
        &mut self.cmd
    }

    fn output_filename(&mut self, path: &Utf8Path) {
        let arg = format!("/OUT:{path}");
        self.cmd.arg(&arg);
    }

    fn add_object(&mut self, path: &Utf8Path) {
        self.cmd.arg(path.as_str());
    }

    fn set_output_kind(&mut self) {
        self.cmd.arg("/DLL");
    }
}

pub struct Command {
    command: PathBuf,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
}

impl Command {
    fn new(command: PathBuf) -> Command {
        Command { command, args: Vec::new(), env: Vec::new() }
    }
    fn args<I: AsRef<OsStr>>(&mut self, args: impl IntoIterator<Item = I>) {
        self.args.extend(args.into_iter().map(|arg| arg.as_ref().to_owned()))
    }

    fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    fn env(&mut self, env: impl AsRef<OsStr>, val: impl AsRef<OsStr>) -> &mut Self {
        self.env.push((env.as_ref().to_owned(), val.as_ref().to_owned()));
        self
    }

    // fn run(self) -> Result<()> {
    //     if res.retcode != 0 {
    //         let flavor = format!("{:?}", self.flavor).to_lowercase();
    //         eprintln!("lld-{} {}", flavor, self.args.join(" "));
    //         eprintln!("{}", res.messages);
    //         bail!("linking failed (see linker output for details)")
    //     }
    //     Ok(())
    // }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::SystemTime;
    use std::{fs, process, thread};

    use camino::{Utf8Path, Utf8PathBuf};
    use target::spec::{get_target_names, Target};

    use super::{link, link_to_new_name};

    /// The error of a link whose linker ended with an error or was ended by a signal
    const FAILED: &str = "linking failed (see linker output for details)";

    /// The error of a link to a new name whose linker ended without an error and left
    /// nothing under the name
    const NO_LIBRARY: &str = "the linker ended without an error and made no library";

    /// The text of a file that has the name of the output before the link
    const EARLIER: &str = "a file";

    /// Whether a test is at its links. One test at a time writes its scripts and
    /// starts programs: a script that one thread has open while another starts a
    /// program cannot be started.
    static LINKING: AtomicBool = AtomicBool::new(false);

    /// The one test that is at its links, until this is dropped
    struct OneAtATime;

    impl OneAtATime {
        fn wait() -> OneAtATime {
            while LINKING.swap(true, Ordering::SeqCst) {
                thread::yield_now();
            }
            OneAtATime
        }
    }

    impl Drop for OneAtATime {
        fn drop(&mut self) {
            LINKING.store(false, Ordering::SeqCst);
        }
    }

    /// The folder of a test, among the temporary files of the system. It is removed
    /// with all that is in it when the test ends, also when the test fails.
    struct Dir(Utf8PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Dir {
        /// The output of the link
        fn out(&self) -> Utf8PathBuf {
            self.0.join("out").join("m.osdi")
        }

        /// What is in the folder of the output, in the order of the names
        fn left(&self) -> Vec<String> {
            let mut left: Vec<String> = fs::read_dir(self.0.join("out"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            left.sort();
            left
        }

        /// What has the name of the output, where nothing else is in its folder
        fn has(&self) -> Has {
            let out = self.out();
            match self.left().as_slice() {
                [] => Has::Nothing,
                [name] if name == "m.osdi" && out.is_dir() => Has::Folder,
                [name] if name == "m.osdi" => {
                    let changed = fs::metadata(&out).unwrap().modified().unwrap();
                    Has::File(fs::read_to_string(&out).unwrap(), changed)
                }
                others => Has::Others(others.to_vec()),
            }
        }
    }

    /// What is in the folder of the output
    #[derive(Debug, PartialEq)]
    enum Has {
        Nothing,
        /// A file under the name of the output: its text, and the time of its last
        /// change
        File(String, SystemTime),
        /// A folder under the name of the output
        Folder,
        /// Not only what has the name of the output
        Others(Vec<String>),
    }

    /// The new folder of the test `test` for the linker of `target`, with the empty
    /// folder `out`, where the output goes
    fn folder(test: &str, target: &str) -> Dir {
        let name = format!("openvaf_linker_{}_{}_{}", process::id(), test, target);
        let dir = Utf8PathBuf::try_from(std::env::temp_dir()).unwrap().join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("out")).unwrap();
        Dir(dir)
    }

    /// What has the name of the output before a link
    #[derive(Clone, Copy, Debug)]
    enum Earlier {
        Nothing,
        /// A file, last changed long before the test
        File,
        /// Such a file that may not be written
        ReadOnly,
        Folder,
    }

    /// Puts what `earlier` says under the name of the output in `dir`. Returns what
    /// has the name then.
    fn lay(dir: &Dir, earlier: Earlier) -> Has {
        let out = dir.out();
        match earlier {
            Earlier::Nothing => (),
            Earlier::Folder => fs::create_dir(&out).unwrap(),
            Earlier::File | Earlier::ReadOnly => {
                fs::write(&out, EARLIER).unwrap();
                let mut touch = process::Command::new("touch");
                touch.arg("-t").arg("200109090146.40").arg(out.as_str());
                assert!(touch.status().unwrap().success());
                if let Earlier::ReadOnly = earlier {
                    fs::set_permissions(&out, fs::Permissions::from_mode(0o444)).unwrap();
                }
            }
        }
        dir.has()
    }

    /// What stands in the place of the linker
    #[derive(Clone, Copy, Debug)]
    enum Program<'a> {
        /// A shell script. For it `$OUT` is the output.
        Script(&'a str),
        /// No file
        NotFound,
        /// A file that may not be executed
        NotExecutable,
    }

    /// Puts `program` in the place of a linker in `dir`. Returns its path.
    fn linker(dir: &Dir, program: Program) -> Utf8PathBuf {
        let file = dir.0.join("linker");
        match program {
            Program::Script(script) => {
                let script = format!("#!/bin/sh\nOUT='{}'\n{}\n", dir.out(), script);
                fs::write(&file, script).unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
            }
            Program::NotFound => (),
            Program::NotExecutable => {
                fs::write(&file, "no program").unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            }
        }
        file
    }

    /// Links to the output in `dir` with the linker of `target`, in whose place
    /// `program` stands. Returns the error of the link.
    fn link_with(dir: &Dir, target: &str, program: Program) -> Result<(), String> {
        let (out, file) = (dir.out(), linker(dir, program));
        let target = Target::search(target).unwrap();
        let mut said: Vec<u8> = Vec::new();
        let linked = link(Some(file), &target, &out, &mut said, |linker| {
            linker.add_object(Utf8Path::new("m.o"))
        });
        linked.map_err(|err| err.to_string())
    }

    /// Links as [`link_with`] does, with [`link_to_new_name`]
    fn link_to_new_name_with(dir: &Dir, target: &str, program: Program) -> Result<(), String> {
        let (out, file) = (dir.out(), linker(dir, program));
        let target = Target::search(target).unwrap();
        let mut said: Vec<u8> = Vec::new();
        let linked = link_to_new_name(Some(file), &target, &out, &mut said, |linker| {
            linker.add_object(Utf8Path::new("m.o"))
        });
        linked.map_err(|err| err.to_string())
    }

    /// What has the name of the output after a link
    #[derive(Clone, Copy, Debug)]
    enum After {
        /// What had it before, a file with its bytes and its time
        AsItWas,
        /// A file with this text
        Text(&'static str),
        /// The file of before with its bytes and another time
        Touched,
        Nothing,
    }

    /// Whether `has` is what `after` says, where `before` had the name before the link
    fn is_after(has: &Has, after: After, before: &Has) -> bool {
        match (after, has) {
            (After::AsItWas, has) => has == before,
            (After::Text(text), Has::File(found, _)) => found == text,
            (After::Touched, Has::File(found, changed)) => {
                found == EARLIER && *before != Has::File(found.clone(), *changed)
            }
            (After::Nothing, Has::Nothing) => true,
            _ => false,
        }
    }

    /// The link does nothing to what has the name of its output, before the linker
    /// and after it, and looks at nothing there, for the linker of every target, as
    /// it did before the library of Linux got another place. A linker that ends
    /// without an error has linked, whether it has made its output or not, and what a
    /// linker that failed or was stopped has written under the name stays. In a row:
    /// what has the name before the link, the script in the place of the linker,
    /// whether the link is made, and what has the name afterwards. For a while the
    /// link set the time of a file under the name and put it back, took a file that
    /// the linker had not written for no output, and removed what a linker that
    /// failed had written.
    #[test]
    fn link_leaves_the_name_of_its_output_to_the_linker() {
        use Earlier::{File, Folder, ReadOnly};
        let _one = OneAtATime::wait();
        let (nothing, as_it_was) = (Earlier::Nothing, After::AsItWas);
        let (cut, library) = (After::Text("cut\n"), After::Text("library\n"));
        let rows: &[(Earlier, &str, bool, After)] = &[
            // the linker writes nothing
            (nothing, "exit 1", false, as_it_was),
            (nothing, "exit 0", true, as_it_was),
            (File, "exit 1", false, as_it_was),
            (File, "kill -9 $$", false, as_it_was),
            (File, "exit 0", true, as_it_was),
            (ReadOnly, "exit 1", false, as_it_was),
            (ReadOnly, "exit 0", true, as_it_was),
            (Folder, "exit 1", false, as_it_was),
            (Folder, "exit 0", true, as_it_was),
            // it writes and fails, or is stopped
            (nothing, "echo cut > \"$OUT\"; exit 1", false, cut),
            (nothing, "echo cut > \"$OUT\"; kill -9 $$", false, cut),
            (File, "echo cut > \"$OUT\"; exit 1", false, cut),
            (File, "echo cut > \"$OUT\"; kill -9 $$", false, cut),
            (File, "rm \"$OUT\"; echo cut > \"$OUT\"; exit 1", false, cut),
            (ReadOnly, "rm -f \"$OUT\"; echo cut > \"$OUT\"; kill -9 $$", false, cut),
            (File, "touch \"$OUT\"; exit 1", false, After::Touched),
            // it removes what has the name
            (File, "rm \"$OUT\"; exit 1", false, After::Nothing),
            (File, "rm \"$OUT\"; exit 0", true, After::Nothing),
            // it makes its output
            (nothing, "echo library > \"$OUT\"; exit 0", true, library),
            (File, "echo library > \"$OUT\"; exit 0", true, library),
            (File, "echo library > \"$OUT.new\"; mv \"$OUT.new\" \"$OUT\"; exit 0", true, library),
        ];
        let mut wrong = Vec::new();
        for target in get_target_names() {
            for &(earlier, script, made, after) in rows {
                let dir = folder("left", target);
                let before = lay(&dir, earlier);
                let linked = link_with(&dir, target, Program::Script(script));
                let expected = if made { Ok(()) } else { Err(FAILED.to_owned()) };
                let has = dir.has();
                if linked != expected || !is_after(&has, after, &before) {
                    let row = format!("{} {:?} `{}`", target, earlier, script);
                    wrong.push(format!("{}: {:?}, {:?}", row, linked, has));
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong: {:#?}", wrong.len(), wrong);
    }

    /// A linker that cannot be started is "not found" for the link, whether no file
    /// has its name or it is a file that may not be executed, as before, and what has
    /// the name of the output is as it was. For a while a linker that was found had
    /// words of its own here too; they are those of [`link_to_new_name`] now.
    #[test]
    fn linker_that_is_not_started_is_not_found() {
        let _one = OneAtATime::wait();
        let mut wrong = Vec::new();
        for target in get_target_names() {
            for program in [Program::NotFound, Program::NotExecutable] {
                for earlier in [Earlier::Nothing, Earlier::File, Earlier::ReadOnly] {
                    let dir = folder("not_started", target);
                    let before = lay(&dir, earlier);
                    let linked = link_with(&dir, target, program);
                    let not_found = "linker not found: ";
                    let said = matches!(&linked, Err(said) if said.starts_with(not_found));
                    let has = dir.has();
                    if !said || has != before {
                        let row = format!("{} {:?} {:?}", target, program, earlier);
                        wrong.push(format!("{}: {:?}, {:?}", row, linked, has));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong: {:#?}", wrong.len(), wrong);
    }

    /// A link to a new name, one that nothing has when the linker starts, for the
    /// linker of every target: a linker that ends without an error and has left
    /// nothing under the name has made no library, which is an error, and a linker
    /// that is found and cannot be started is not "not found". What a linker that
    /// failed has written stays under the name: the caller removes it. In a row: the
    /// program in the place of the linker, the error (the whole text, or its start
    /// where it ends with `: `; none: the link is made), and what has the name
    /// afterwards.
    #[test]
    fn link_to_a_new_name_knows_a_linker_that_made_nothing() {
        let _one = OneAtATime::wait();
        let (cut, library) = (After::Text("cut\n"), After::Text("library\n"));
        let rows: &[(Program, Option<&str>, After)] = &[
            (Program::Script("exit 0"), Some(NO_LIBRARY), After::Nothing),
            (Program::Script("echo library > \"$OUT\"; exit 0"), None, library),
            (Program::Script("exit 1"), Some(FAILED), After::Nothing),
            (Program::Script("kill -9 $$"), Some(FAILED), After::Nothing),
            (Program::Script("echo cut > \"$OUT\"; exit 1"), Some(FAILED), cut),
            (Program::Script("echo cut > \"$OUT\"; kill -9 $$"), Some(FAILED), cut),
            (Program::NotFound, Some("linker not found: "), After::Nothing),
            (Program::NotExecutable, Some("the linker cannot be started: "), After::Nothing),
        ];
        let mut wrong = Vec::new();
        for target in get_target_names() {
            for &(program, error, after) in rows {
                let dir = folder("new_name", target);
                let linked = link_to_new_name_with(&dir, target, program);
                let said = match (&linked, error) {
                    (Ok(()), None) => true,
                    (Err(said), Some(error)) if error.ends_with(": ") => said.starts_with(error),
                    (Err(said), Some(error)) => said == error,
                    _ => false,
                };
                let has = dir.has();
                if !said || !is_after(&has, after, &Has::Nothing) {
                    wrong.push(format!("{} {:?}: {:?}, {:?}", target, program, linked, has));
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong: {:#?}", wrong.len(), wrong);
    }

    /// The link to a new name does not look at the name before the linker starts: a
    /// file that lies there counts as what the linker has made. The caller removes
    /// what lies under the name before.
    #[test]
    fn link_to_a_new_name_takes_a_file_that_lay_there_for_the_output() {
        let _one = OneAtATime::wait();
        for target in get_target_names() {
            let dir = folder("lay_there", target);
            let before = lay(&dir, Earlier::File);
            let linked = link_to_new_name_with(&dir, target, Program::Script("exit 0"));
            assert_eq!(linked, Ok(()), "{}", target);
            assert_eq!(dir.has(), before, "{}", target);
        }
    }
}
