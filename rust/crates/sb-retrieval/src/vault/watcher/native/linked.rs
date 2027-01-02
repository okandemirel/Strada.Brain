//! A file with more than one name, outside macOS: the watch of its folder does not hear what is
//! written through a name elsewhere, so the file is watched too.

use std::collections::HashMap;
use std::path::Path;

use notify::{RecursiveMode, Watcher};

use super::{PER_FILE, Source};

/// Tracked path to the file watched for it and that file's device and inode. The system has one
/// watch for a file, however many of its names are tracked.
#[derive(Default)]
pub(super) struct Linked(HashMap<String, (String, (u64, u64))>);

impl Linked {
    /// A notice of one tracked name of a file is one of every tracked name of it.
    pub(super) fn add_siblings(&self, paths: &mut Vec<String>) {
        let named: Vec<(u64, u64)> = self
            .0
            .values()
            .filter(|(file, _)| paths.contains(file))
            .map(|(_, id)| *id)
            .collect();
        for (file, id) in self.0.values() {
            if named.contains(id) && !paths.contains(file) {
                paths.push(file.clone());
            }
        }
    }
}

/// The device and inode of a file that has more than one name.
#[cfg(unix)]
fn other_names(file: &str) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(file).ok()?;
    (metadata.is_file() && metadata.nlink() > 1).then(|| (metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn other_names(_: &str) -> Option<(u64, u64)> {
    None
}

impl Source {
    /// Watches `file`, which the tracked `path` is or leads to, when it has other names.
    pub(super) fn watch_linked(&self, path: &str, file: &str) {
        if PER_FILE || self.polling || self.refusal.is_some() {
            return;
        }
        let found = other_names(file);
        let before = self.linked_files.borrow().0.get(path).cloned();
        // Another file took the name: the old one's watch goes with it.
        if before.is_some_and(|(old, id)| old != file || found != Some(id)) {
            self.release_linked(path);
        }
        let Some(id) = found else {
            return;
        };
        self.linked_files
            .borrow_mut()
            .0
            .insert(path.to_owned(), (file.to_owned(), id));
        if let Some(error) = self.watch_system(file, RecursiveMode::NonRecursive) {
            self.failed(&error, path);
        }
    }

    /// Ends the watch a linked file had of its own.
    pub(super) fn release_linked(&self, path: &str) {
        let Some((file, id)) = self.linked_files.borrow_mut().0.remove(path) else {
            return;
        };
        if let Some(watcher) = self.watcher.borrow_mut().as_mut() {
            // The system may have dropped it by itself.
            let _ = watcher.unwatch(Path::new(&file));
            // That was the watch of every name of the file: another tracked one takes it up.
            let linked = self.linked_files.borrow();
            if let Some((other, _)) = linked.0.values().find(|(_, other)| *other == id) {
                let _ = watcher.watch(Path::new(other), RecursiveMode::NonRecursive);
            }
        }
    }
}
