//! `openFileInsideRoot` and `writeFileInsideRoot` of `src/agents/tools/file-write.ts`.

use std::fs::File;
use std::future::ready;
use std::io::Write;
use std::rc::Rc;

use sb_js::path;
use sb_rt::common::rename::FsError;
use sb_rt::start;

use crate::Error;
use crate::security::open_no_follow::{null_byte, open_no_follow};

fn real_path(of: &str) -> Result<String, Error> {
    if of.contains('\0') {
        return Err(null_byte(of));
    }
    sb_log::node_fs::canonicalize(of)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| Error::Fs(FsError::new(&e, &format!("realpath '{of}'"))))
}

/// The write, contained at write time as `validatePath` contained it at check time: the parent
/// is resolved again, and the file opened through [`open_no_follow`].
pub async fn write_file_inside_root(
    root_path: &str,
    target_path: &str,
    content: &str,
    exclusive: bool,
) -> Result<(), Error> {
    let handle = start(open_file_inside_root(
        root_path.to_owned(),
        target_path.to_owned(),
        exclusive,
    ))
    .await?;
    let written = ready((&*handle).write_all(content.as_bytes())).await;
    drop(handle);
    ready(()).await; // close
    written.map_err(|e| Error::Fs(FsError::new(&e, "write")))
}

/// The open half, for a caller that streams. The paths are owned so that it can be
/// [`start`]ed, as each call of it is.
pub async fn open_file_inside_root(
    root_path: String,
    target_path: String,
    exclusive: bool,
) -> Result<Rc<File>, Error> {
    let parent = path::dirname(&target_path);
    let (real_parent, real_root) = ready((real_path(&parent), real_path(&root_path))).await;
    // A NUL is refused before either call is made, so that error comes first.
    if root_path.contains('\0') && !parent.contains('\0') {
        return Err(null_byte(&root_path));
    }
    let (real_parent, real_root) = (real_parent?, real_root?);
    if !(real_parent == real_root || real_parent.starts_with(&format!("{real_root}{}", path::SEP)))
    {
        return Err(Error::ParentEscaped);
    }
    let kind = if exclusive {
        libc::O_EXCL
    } else {
        libc::O_TRUNC
    };
    let flags = libc::O_WRONLY | libc::O_CREAT | kind;
    start(open_no_follow(target_path, flags, Some(0o644))).await
}
