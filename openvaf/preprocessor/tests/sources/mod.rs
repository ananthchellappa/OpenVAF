//! The file system of a test: one text, which is its only file.

use std::cell::RefCell;
use std::sync::Arc;

use preprocessor::SourceProvider;
use vfs::{FileId, FileReadError, Vfs, VfsPath};

pub struct Sources(RefCell<Vfs>);

impl Sources {
    /// The file system whose only file is `path` with the text `text`, and that file
    pub fn with_file(path: &str, text: &str) -> (Sources, FileId) {
        let mut vfs = Vfs::default();
        let file = vfs.add_virt_file(path, text.to_owned().into());
        (Sources(RefCell::new(vfs)), file)
    }
}

impl SourceProvider for Sources {
    fn include_dirs(&self, _root_file: FileId) -> Arc<[VfsPath]> {
        Arc::new([])
    }

    fn macro_flags(&self, _file_root: FileId) -> Arc<[Arc<str>]> {
        Arc::new([])
    }

    fn file_text(&self, file: FileId) -> Result<Arc<str>, FileReadError> {
        self.0.borrow().file_contents(file).map(Arc::from)
    }

    fn file_path(&self, file: FileId) -> VfsPath {
        self.0.borrow().file_path(file)
    }

    fn file_id(&self, path: VfsPath) -> FileId {
        self.0.borrow_mut().ensure_file_id(path)
    }
}
