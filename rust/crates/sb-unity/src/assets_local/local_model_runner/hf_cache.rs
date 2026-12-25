//! Which revision of a model's weights is asked for, and what the cache and a fetch say.

use std::sync::LazyLock;

use sb_js::jsre::RegExp;
use sb_js::{JsString, path};

use super::layout::{self, hf_weights_dir, snapshot_holds_weights, snapshot_names};
use super::pinning::adopt_downloaded_weights_once;
use crate::assets_local::model_catalog::LocalModelSpec;
use crate::assets_local::weights_lock::{is_commit_sha, pin_for, read_weights_lock};
use crate::fsx;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Catalog,
    Lock,
    None,
}

pub(super) struct WeightsRevision {
    pub revision: Option<String>,
    pub source: Source,
}

/// The revision every fetch, draw and readiness check of this model uses: the catalog's when it
/// pins one, else the commit the first download recorded, else none yet.
pub(super) fn weights_revision_for(spec: &LocalModelSpec) -> Result<WeightsRevision, String> {
    adopt_downloaded_weights_once();
    if let Some(revision) = &spec.weights_revision {
        return Ok(WeightsRevision {
            revision: Some(revision.clone()),
            source: Source::Catalog,
        });
    }
    let pins = read_weights_lock(&layout::weights_lock())?;
    Ok(match pin_for(&pins, &spec.id, &spec.weights_ref) {
        Some(pin) => WeightsRevision {
            revision: Some(pin.revision.clone()),
            source: Source::Lock,
        },
        None => WeightsRevision {
            revision: None,
            source: Source::None,
        },
    })
}

pub(super) enum Snapshot {
    Adopted { revision: String, detail: String },
    NotDownloaded(String),
    Ambiguous(String),
    Incomplete(String),
}

/// The one cached snapshot of a model's weights repo that adoption may pin, or why none.
pub(super) fn downloaded_snapshot(spec: &LocalModelSpec) -> Snapshot {
    let root = hf_weights_dir(&spec.weights_ref);
    let snapshots = path::join(&[&root, "snapshots"]);
    // No snapshots directory: nothing was downloaded through huggingface_hub.
    let names = snapshot_names(&snapshots).unwrap_or_default();
    if names.is_empty() {
        return Snapshot::NotDownloaded("no cached snapshot".to_owned());
    }
    let complete = |name: &str| snapshot_holds_weights(spec, &path::join(&[&snapshots, name]));
    let main = fsx::read_text(&path::join(&[&root, "refs", "main"]))
        .map(|text| sb_js::trim(&text).to_owned())
        .unwrap_or_default();
    if is_commit_sha(&main) && complete(&main) {
        return Snapshot::Adopted {
            revision: main,
            detail: "from refs/main".to_owned(),
        };
    }
    let whole: Vec<&String> = names.iter().filter(|name| complete(name)).collect();
    match whole.as_slice() {
        [] => Snapshot::Incomplete(format!(
            "none of its {} cached snapshot(s) holds every file the driver loads",
            names.len()
        )),
        [only] if is_commit_sha(only) => Snapshot::Adopted {
            revision: (*only).clone(),
            detail: "the only complete snapshot".to_owned(),
        },
        [only] => Snapshot::Ambiguous(format!(
            "its only complete snapshot (\"{only}\") is not named by a commit"
        )),
        several => Snapshot::Ambiguous(format!(
            "{} complete snapshots and no refs/main naming one of them",
            several.len()
        )),
    }
}

/// `--revision=<rev>` for pinned weights, as one token.
pub(super) fn revision_args(revision: Option<&str>) -> Vec<String> {
    revision
        .map(|r| format!("--revision={r}"))
        .into_iter()
        .collect()
}

static SERVED: LazyLock<RegExp> =
    LazyLock::new(|| match RegExp::from_str(r"^REVISION (\S+)\s*$", "gmu") {
        Ok(re) => re,
        Err(e) => panic!("a fixed expression does not compile: {}", e.message),
    });

/// The one commit a weights fetch reports it was served (`REVISION <sha>` lines), nothing when
/// it reported none, or why its files cannot be trusted.
///
/// # Errors
///
/// The files came from several commits.
pub fn served_weights_revision(stdout: &str) -> Result<Option<String>, String> {
    let units: Vec<u16> = stdout.encode_utf16().collect();
    let mut lines = SERVED.clone();
    let mut served: Vec<String> = Vec::new();
    while let Some(m) = lines.exec(&units) {
        let named = m.group(&units, 1).map(String::from_utf16_lossy);
        if let Some(sha) = named.filter(|sha| is_commit_sha(sha))
            && !served.contains(&sha)
        {
            served.push(sha);
        }
    }
    if served.len() > 1 {
        let short: Vec<String> = served
            .iter()
            .map(|s| {
                JsString::from(s.as_str())
                    .slice(0, Some(12))
                    .to_string_lossy()
            })
            .collect();
        return Err(format!(
            "the weights came from several commits ({})",
            short.join(", ")
        ));
    }
    Ok(served.into_iter().next())
}

/// A file in a snapshot whose blob is still downloading is not there yet.
pub(super) fn blob_is_complete(file: &str) -> bool {
    let size = |of: &str| std::fs::metadata(of).map(|found| found.len());
    if let Ok(target) = std::fs::canonicalize(file) {
        let target = target.to_string_lossy();
        if fsx::exists(&format!("{target}.incomplete")) {
            return false;
        }
        if let Ok(size) = size(&target) {
            return size > 0;
        }
    }
    // Not a link, or the target is gone: judge the path itself.
    size(file).is_ok_and(|size| size > 0) && !fsx::exists(&format!("{file}.incomplete"))
}
