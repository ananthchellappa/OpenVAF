//! A library that cannot be written is an error with a message.
//!
//! The object files of a library are written beside it, and the library is linked of them.
//! Where one of them cannot be written (the folder is read-only, the disk is full, a folder
//! has its name), the compiler says which file and why, and leaves no file behind. Before,
//! it was a panic of the compiler: an assertion on what LLVM returned.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_opts;

/// Two modules: the library is linked of nine object files, four of each module and one
/// of the descriptors
const SOURCE: &str = "`include \"disciplines.vams\"\nmodule top(a, b);\n    inout a, b;\n    \
                      electrical a, b;\n    analog I(a, b) <+ 1m * V(a, b);\nendmodule\nmodule \
                      other(a, b);\n    inout a, b;\n    electrical a, b;\n    analog I(a, b) <+ \
                      2m * V(a, b);\nendmodule\n";

/// What the compiler says of `lib_file`, and what is in the folder of it afterwards
fn compile_into(root_file: &Utf8PathBuf, lib_file: &Utf8PathBuf) -> (String, Vec<String>) {
    let mut opts = compile_opts(root_file, true);
    opts.output = openvaf::CompilationDestination::Path { lib_file: lib_file.clone() };
    let err = match openvaf::compile(&opts) {
        Ok(_) => panic!("{lib_file} was written"),
        Err(err) => format!("{err:#}"),
    };
    let mut left: Vec<String> = std::fs::read_dir(lib_file.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    (err, left)
}

/// The folder of the library is read-only: no object file can be written
#[cfg(unix)]
pub fn folder_read_only() -> Result<()> {
    use std::fs::{set_permissions, Permissions};
    use std::os::unix::fs::PermissionsExt;

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_not_written_ro");
    let _ = set_permissions(&dir, Permissions::from_mode(0o755));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_not_written_ro.va");
    std::fs::write(&root_file, SOURCE)?;
    set_permissions(&dir, Permissions::from_mode(0o555))?;
    // who may write anywhere (root) is not stopped by the mode of a folder
    if std::fs::write(dir.join("probe"), "").is_ok() {
        std::fs::remove_dir_all(&dir)?;
        return Ok(());
    }

    let lib_file = dir.join("top.osdi");
    let (err, left) = compile_into(&root_file, &lib_file);
    set_permissions(&dir, Permissions::from_mode(0o755))?;
    assert!(err.contains("cannot be written"), "{err}");
    assert!(err.contains(dir.join("top.o").as_str()), "{err}");
    assert!(left.is_empty(), "left in the folder: {left:?}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[cfg(not(unix))]
pub fn folder_read_only() -> Result<()> {
    Ok(())
}

/// One object file cannot be written (a folder has its name) and the others can: those
/// that were written are removed again
pub fn one_object_file() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let dir = Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_not_written_one");
    let _ = std::fs::remove_dir_all(&dir);
    let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_not_written_one.va");
    std::fs::write(&root_file, SOURCE)?;
    // each object file in turn: that of the descriptors (top.o) and the four of each module
    let object_files =
        ["top.o", "top.o1", "top.o2", "top.o3", "top.o4", "top.o5", "top.o6", "top.o7", "top.o8"];
    for blocked in object_files {
        std::fs::create_dir_all(dir.join(blocked))?;
        let (err, left) = compile_into(&root_file, &dir.join("top.osdi"));
        assert!(err.contains("cannot be written"), "{blocked}: {err}");
        assert!(err.contains(dir.join(blocked).as_str()), "{blocked}: {err}");
        assert_eq!(left, [blocked], "{blocked}: left in the folder");
        std::fs::remove_dir(dir.join(blocked))?;
    }
    // with none in the way the library is written, and the object files are gone
    let mut opts = compile_opts(&root_file, true);
    opts.output = openvaf::CompilationDestination::Path { lib_file: dir.join("top.osdi") };
    assert!(matches!(openvaf::compile(&opts)?, openvaf::CompilationTermination::Compiled { .. }));
    let left: Vec<_> = std::fs::read_dir(&dir)?.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(left, ["top.osdi"], "left in the folder");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
