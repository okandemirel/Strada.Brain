//! The watch a file has of its own. macOS has one for every file; elsewhere a file with more
//! than one name has one too, as the watch of its folder does not hear what is written through
//! a name elsewhere.

use std::path::Path;

use notify::{RecursiveMode, Watcher};

use super::{PER_FILE, Source};

#[cfg(unix)]
fn has_other_names(file: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.nlink() > 1)
}

#[cfg(not(unix))]
fn has_other_names(_: &str) -> bool {
    false
}

impl Source {
    /// The watch a file has of its own, on whatever its name leads to now.
    pub(super) fn watch_file(&self, path: &str) {
        self.watch_linked(path, path);
        if PER_FILE && !self.polling {
            self.watch(path, RecursiveMode::NonRecursive);
        }
    }

    pub(super) fn unwatch_file(&self, path: &str) {
        if PER_FILE && !self.polling {
            self.unwatch(path);
        }
    }

    /// Watches `file`, which the tracked `path` is or leads to, when it has other names.
    pub(super) fn watch_linked(&self, path: &str, file: &str) {
        if PER_FILE || self.polling || self.refusal.is_some() {
            return;
        }
        let linked = has_other_names(file);
        let before = self.linked_files.borrow().get(path).cloned();
        if before.is_some_and(|old| !linked || old != file) {
            self.release_linked(path);
        }
        if !linked {
            return;
        }
        self.linked_files
            .borrow_mut()
            .insert(path.to_owned(), file.to_owned());
        // Another file under the same name takes the old one's place here.
        if let Some(error) = self.watch_system(file, RecursiveMode::NonRecursive) {
            self.failed(&error, path);
        }
    }

    /// Ends the watch a linked file had of its own.
    pub(super) fn release_linked(&self, path: &str) {
        let Some(file) = self.linked_files.borrow_mut().remove(path) else {
            return;
        };
        // Another followed link may lead to the same file.
        if self.linked_files.borrow().values().any(|f| *f == file) {
            return;
        }
        if let Some(watcher) = self.watcher.borrow_mut().as_mut() {
            // The system may have dropped it by itself.
            let _ = watcher.unwatch(Path::new(&file));
        }
    }
}
