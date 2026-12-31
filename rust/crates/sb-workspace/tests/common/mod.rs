//! What the ported cases share.

#![allow(dead_code, unused_imports, clippy::unwrap_used)]

use std::path::Path;

pub use sb_replay::TempDir;

/// `path` with the system's separator throughout, as the product names files: a `/` a case
/// joined with is `\` on Windows.
pub fn native(path: impl Into<String>) -> String {
    let path = path.into();
    match cfg!(windows) {
        true => path.replace('/', "\\"),
        false => path,
    }
}

pub fn put(root: &str, rel: &str, body: &str) -> String {
    let file = format!("{root}/{rel}");
    std::fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
    std::fs::write(&file, body).unwrap();
    file
}

pub fn read(root: &str, rel: &str) -> String {
    std::fs::read_to_string(format!("{root}/{rel}")).unwrap()
}

pub fn exists(root: &str, rel: &str) -> bool {
    Path::new(&format!("{root}/{rel}")).exists()
}

pub fn mkdir(root: &str, rel: &str) {
    std::fs::create_dir_all(format!("{root}/{rel}")).unwrap();
}

pub fn link(to: &str, at: &str) {
    sb_log::node_fs::symlink(to, at).unwrap();
}

pub fn run<T: Clone + 'static>(main: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(main).unwrap()
}

/// The original names a commit's files with `relative()`, which gives `\` on Windows: the
/// cases read the lists with `/` there too.
pub trait Slashed {
    fn slashed(self) -> Self;
}

impl Slashed for sb_workspace::agents::multi::workspace_commit_result::WorkspaceCommitResult {
    fn slashed(mut self) -> Self {
        if cfg!(windows) {
            let lists = [
                Some(&mut self.written),
                Some(&mut self.conflicts),
                self.refused_system_owned.as_mut(),
                self.refused_framework_package.as_mut(),
                Some(&mut self.removed),
                Some(&mut self.deleted),
                Some(&mut self.failed),
            ];
            for entry in lists.into_iter().flatten().flatten() {
                *entry = entry.replace('\\', "/");
            }
        }
        self
    }
}

/// A file or folder opened to set its times: Windows sets them only through a handle that may,
/// and opens a folder only when asked for one.
pub fn for_times(path: &str) -> std::fs::File {
    let mut open = std::fs::File::options();
    open.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS.
        open.access_mode(0x100).custom_flags(0x0200_0000);
    }
    open.open(path).unwrap()
}
