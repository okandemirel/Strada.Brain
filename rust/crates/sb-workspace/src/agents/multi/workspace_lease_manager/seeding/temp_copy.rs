//! Seed a temp-copy lease: the tree as `cpSync` with the seed filter would copy it, timestamps
//! preserved and links copied as links.

#[cfg(unix)]
use std::fs::File;
use std::fs::{self, FileTimes};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sb_js::dir::read_dir_sorted;
use sb_js::path;
use sb_log::node_fs;
use sb_rt::start;

use super::super::super::lease_seed_revision::read_head;
use super::super::manager::Inner;
use super::map_with_concurrency;
use crate::error::Result;
use crate::fsx;

/// What `utimes` writes for the `Date` a stat holds: the milliseconds rounded as `Math.round`
/// does, taken back apart from a double of seconds.
pub(super) fn date_time(seconds: i64, nanoseconds: i64) -> SystemTime {
    let ms = seconds as f64 * 1e3 + nanoseconds as f64 / 1e6;
    let time = (ms + 0.5).floor() / 1000.0;
    let mut whole = time.trunc() as i64;
    let mut nanos = ((time - time.trunc()) * 1e9) as i64;
    if nanos < 0 {
        nanos += 1_000_000_000;
        whole -= 1;
    }
    let second = Duration::from_secs(whole.unsigned_abs());
    let at = if whole < 0 {
        UNIX_EPOCH - second
    } else {
        UNIX_EPOCH + second
    };
    at + Duration::from_nanos(nanos.unsigned_abs())
}

fn set_times(target: &str, stats: &fs::Metadata) -> Result<()> {
    let (atime, mtime) = (node_fs::atime(stats), node_fs::mtime(stats));
    let times = FileTimes::new()
        .set_accessed(date_time(atime.0, atime.1))
        .set_modified(date_time(mtime.0, mtime.1));
    // Windows sets times through a handle that may write attributes.
    #[cfg(not(windows))]
    let opened = File::open(target);
    #[cfg(windows)]
    let opened = {
        use std::os::windows::fs::OpenOptionsExt as _;
        /// `FILE_WRITE_ATTRIBUTES`.
        const WRITE_ATTRIBUTES: u32 = 0x100;
        fs::OpenOptions::new()
            .access_mode(WRITE_ATTRIBUTES)
            .open(target)
    };
    opened
        .and_then(|file| file.set_times(times))
        .map_err(|e| fsx::error(&e, "utime", target))?;
    Ok(())
}

#[cfg(any(test, feature = "test-hooks"))]
type AfterCopy = Rc<dyn Fn(&str)>;

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static AFTER_COPY: std::cell::RefCell<Option<AfterCopy>> = std::cell::RefCell::default();
}

/// Called with each file a temporary copy has just taken, for a test that acts in between.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_after_copy(seen: Option<AfterCopy>) {
    AFTER_COPY.with_borrow_mut(|held| *held = seen);
}

pub(in super::super) async fn create_temp_copy(
    inner: Rc<Inner>,
    source_root: String,
    workspace_path: String,
) -> Result<Option<String>> {
    // Before the first byte is copied.
    let head = start(read_head(inner.command_runner.clone(), source_root.clone())).await;
    fsx::io(fsx::make_dirs_async(&path::dirname(&workspace_path))).await?;
    start(copy_tree(
        inner,
        source_root.clone(),
        source_root,
        workspace_path,
    ))
    .await?;
    Ok(head)
}

/// The recursive half: entries the seed filter rejects are skipped with their whole subtree.
fn copy_tree(
    inner: Rc<Inner>,
    source_root: String,
    source: String,
    target: String,
) -> std::pin::Pin<Box<dyn Future<Output = Result<()>>>> {
    Box::pin(async move {
        // The root is followed: a project reached through a symlink is not copied as a link.
        let stats = if source == source_root {
            fsx::io(fs::metadata(&source))
                .await
                .map_err(|e| fsx::error(&e, "stat", &source))?
        } else {
            fsx::io(fs::symlink_metadata(&source))
                .await
                .map_err(|e| fsx::error(&e, "lstat", &source))?
        };

        if stats.is_dir() {
            fsx::io(fsx::make_dirs_async(&target)).await?;
            let entries = fsx::io(read_dir_sorted(&source))
                .await
                .map_err(|e| fsx::error(&e, "scandir", &source))?;
            let kept: Vec<String> = entries
                .into_iter()
                .map(|entry| entry.name)
                .filter(|name| inner.should_copy_entry(&source_root, &path::join(&[&source, name])))
                .collect();
            let count = kept.len();
            let worker = move |index: usize| {
                let (inner, root) = (inner.clone(), source_root.clone());
                let name = kept.get(index).cloned().unwrap_or_default();
                let from = path::join(&[&source, &name]);
                let to = path::join(&[&target, &name]);
                start(copy_tree(inner, root, from, to))
            };
            // `await mapWithConcurrency(kept, ..)`.
            return start(map_with_concurrency(count, Rc::new(worker))).await;
        }

        if stats.file_type().is_symlink() {
            let link = fsx::io(fs::read_link(&source))
                .await
                .map_err(|e| fsx::error(&e, "readlink", &source))?;
            fsx::io(fsx::remove_file(&target)).await?;
            let link = link.to_string_lossy().into_owned();
            fsx::io(node_fs::symlink(&link, &target))
                .await
                .map_err(|e| fsx::error2(&e, "symlink", &link, &target))?;
            return Ok(());
        }

        // Sockets, FIFOs and devices are not project content.
        if !stats.is_file() {
            return Ok(());
        }

        fsx::io(fsx::copy_file(&source, &target)).await?;
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(seen) = AFTER_COPY.with_borrow(Clone::clone) {
            seen(&source);
        }
        // The seed snapshot compares mtimes.
        fsx::io(set_times(&target, &stats)).await
    })
}
