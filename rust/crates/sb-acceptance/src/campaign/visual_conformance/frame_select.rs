//! The newest frame this sprint captured of the running game.

use std::fs;
use std::path::Path;

use sb_js::JsError;
use sb_js::dir::{Kind, read_dir_sorted};
use sb_js::path::join;

use crate::campaign::device_run::DEVICE_CAPTURE_DIR;
use crate::campaign::file_freshness::written_before;

/// Directory entries the frame scan will walk before disclosing truncation.
const FRAME_SCAN_BUDGET: usize = 20_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameSelection {
    pub path: Option<String>,
    pub captured_at_ms: Option<f64>,
    pub reason: Option<String>,
    /// True when the walk hit its budget, so "newest" may not be the newest.
    pub truncated: Option<bool>,
}

/// `stat.mtimeMs`.
#[cfg(unix)]
fn mtime_ms(meta: &fs::Metadata) -> Option<f64> {
    use std::os::unix::fs::MetadataExt;
    Some(meta.mtime() as f64 * 1000.0 + meta.mtime_nsec() as f64 / 1e6)
}

#[cfg(not(unix))]
fn mtime_ms(meta: &fs::Metadata) -> Option<f64> {
    let since = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH);
    let since = since.ok()?;
    Some(since.as_secs() as f64 * 1e3 + f64::from(since.subsec_nanos()) / 1e6)
}

/// Only under `Recordings/`, and bounded by the sprint's own start.
pub fn select_gameplay_frame(project_root: &str, since_ms: f64) -> Result<FrameSelection, JsError> {
    let root = join(&[project_root, "Recordings"]);
    if !Path::new(&root).exists() {
        return Ok(FrameSelection {
            reason: Some("the project has no Recordings/ directory".to_owned()),
            ..FrameSelection::default()
        });
    }
    let mut scanned = 0_usize;
    let mut truncated = false;
    let mut best: Option<(String, f64)> = None;
    let mut stack = vec![root];
    while !stack.is_empty() {
        if scanned >= FRAME_SCAN_BUDGET {
            truncated = true;
            break;
        }
        let Some(dir) = stack.pop() else { break };
        let Ok(entries) = read_dir_sorted(&dir) else {
            continue;
        };
        for entry in entries {
            scanned += 1;
            let full = join(&[&dir, &entry.name]);
            if entry.kind == Kind::Directory {
                // A device's screen is not the game's frame.
                if entry.name != DEVICE_CAPTURE_DIR {
                    stack.push(full);
                }
                continue;
            }
            if !re!(r"\.(png|jpg|jpeg)$", "i").test(&entry.name)? {
                continue;
            }
            // An unreadable entry is passed over.
            let Some(mtime) = fs::metadata(&full).ok().as_ref().and_then(mtime_ms) else {
                continue;
            };
            if written_before(mtime, since_ms) {
                continue;
            }
            if best.as_ref().is_none_or(|(_, newest)| mtime > *newest) {
                best = Some((full, mtime));
            }
        }
    }
    let truncated = truncated.then_some(true);
    Ok(match best {
        None => FrameSelection {
            reason: Some("no frame under Recordings/ was captured during this sprint".to_owned()),
            truncated,
            ..FrameSelection::default()
        },
        Some((path, mtime)) => FrameSelection {
            path: Some(path),
            captured_at_ms: Some(mtime),
            reason: None,
            truncated,
        },
    })
}
