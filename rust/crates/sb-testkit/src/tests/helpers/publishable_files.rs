//! `tests/helpers/publishable-files.ts`: the files a repository-wide guard reads, every file git
//! would publish from this checkout.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Stdio};

use sb_js::path;
use sb_log::node_fs::reason;

/// A file of the list that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Zstd(String),
}

/// `git` without the `GIT_*` of the environment: a hook's `GIT_DIR` would list another repository.
fn git() -> Command {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command
}

/// Tracked files, and new ones not ignored. Regular files only: a submodule is its own
/// repository, and a symlink points outside this one. `None` when git cannot list them.
#[must_use]
pub fn publishable_files(root: &str) -> Option<Vec<String>> {
    let out = git()
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut seen = BTreeSet::new();
    Some(
        text.split('\0')
            .filter(|f| !f.is_empty() && seen.insert(f.to_string()))
            .filter(|f| {
                std::fs::symlink_metadata(Path::new(&path::join(&[root, f])))
                    .is_ok_and(|m| m.is_file())
            })
            .map(str::to_owned)
            .collect(),
    )
}

/// A publishable file's text, or `None` for a binary file (one holding a NUL). A `.zst` file is
/// unpacked and its text read.
pub fn read_publishable_text(file: &str, root: &str) -> Result<Option<String>, ReadError> {
    let full = path::join(&[root, file]);
    let mut bytes = std::fs::read(&full)
        .map_err(|e| ReadError::Io(format!("{}, open '{full}'", reason(&e))))?;
    if file.ends_with(".zst") {
        bytes = zstd::stream::decode_all(bytes.as_slice())
            .map_err(|e| ReadError::Zstd(format!("{e}: {full}")))?;
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok((!text.contains('\0')).then_some(text))
}
