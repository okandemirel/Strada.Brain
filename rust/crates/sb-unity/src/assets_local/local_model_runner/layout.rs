//! Where the venv, scripts, weights and markers are, and what is measured there.

use sb_js::{dir::Kind, path};
use sb_rt::common::strada_home_entry::resolve_strada_home_entry;

use super::hf_cache::{blob_is_complete, weights_revision_for};
use crate::assets_local::machine;
use crate::assets_local::model_catalog::LocalModelSpec;
use crate::assets_local::weights_lock::{WEIGHTS_LOCK_FILE, is_commit_sha};
use crate::fsx;

/// Read at call time so a boot probe can point it at a throwaway directory.
pub(super) fn root_dir() -> String {
    machine::var("STRADA_ASSETS_LOCAL_ROOT")
        .unwrap_or_else(|| resolve_strada_home_entry(&["assets-local"]))
}

pub(super) fn under_root(name: &str) -> String {
    path::join(&[&root_dir(), name])
}

pub(super) fn venv() -> String {
    under_root("venv")
}

pub(super) fn scripts() -> String {
    under_root("scripts")
}

pub(super) fn weights() -> String {
    under_root("weights")
}

/// Written once the venv has been measured to import rembg and onnxruntime; holds the venv
/// identity it was measured on.
pub(super) fn rmbg_ready() -> String {
    under_root(".rmbg-ready")
}

/// The commits each model's weights are pinned to.
pub(super) fn weights_lock() -> String {
    under_root(WEIGHTS_LOCK_FILE)
}

/// Where `huggingface_hub` caches one repo's files under `HF_HOME=weights/`.
#[must_use]
pub fn hf_weights_dir(weights_ref: &str) -> String {
    let folder = format!("models--{}", weights_ref.replace('/', "--"));
    path::join(&[&weights(), "hub", &folder])
}

pub(super) struct Found {
    pub rel: String,
    pub size: u64,
}

/// Every file under `dir`, depth-bounded, resolving symlinks for the sizes.
pub(super) fn files_under(dir: &str, depth: i32) -> Vec<Found> {
    let mut out = Vec::new();
    if depth < 0 {
        return out;
    }
    let Ok(entries) = fsx::read_dir(dir) else {
        return out;
    };
    for entry in entries {
        let full = path::join(&[dir, &entry.name]);
        // A link to a directory is no directory to `isDirectory`, and the HF cache is built of
        // links: `stat` follows them. A dangling link is not a weight file.
        let Ok(found) = std::fs::metadata(&full) else {
            continue;
        };
        let is_dir = match entry.kind {
            Kind::File => false,
            Kind::Directory => true,
            Kind::Symlink | Kind::Other => found.is_dir(),
        };
        if is_dir {
            for nested in files_under(&full, depth - 1) {
                out.push(Found {
                    rel: format!("{}/{}", entry.name, nested.rel),
                    size: nested.size,
                });
            }
        } else {
            out.push(Found {
                rel: entry.name,
                size: found.len(),
            });
        }
    }
    out
}

/// The entries of `snapshots` that can be a snapshot: directories and links.
pub(super) fn snapshot_names(snapshots: &str) -> Option<Vec<String>> {
    let entries = fsx::read_dir(snapshots).ok()?;
    Some(
        entries
            .into_iter()
            .filter(|e| matches!(e.kind, Kind::Directory | Kind::Symlink))
            .map(|e| e.name)
            .collect(),
    )
}

/// The snapshot directory of the revision the driver will load, or nothing when the cache
/// names none.
pub(super) fn hf_snapshot_dir(spec: &LocalModelSpec) -> Option<String> {
    // An unreadable weights lock names no revision this install can trust.
    let pinned = weights_revision_for(spec).ok()?;
    let root = hf_weights_dir(&spec.weights_ref);
    let snapshots = path::join(&[&root, "snapshots"]);
    if !fsx::exists(&snapshots) {
        // A cache laid down by something other than huggingface_hub: the root is the revision.
        return fsx::exists(&root).then_some(root);
    }
    let wanted = pinned.revision.as_deref().unwrap_or("main");
    // A commit has no refs/ file: the cache names its snapshot by the commit itself.
    if is_commit_sha(wanted) {
        let dir = path::join(&[&snapshots, wanted]);
        return fsx::exists(&dir).then_some(dir);
    }
    if let Ok(text) = fsx::read_text(&path::join(&[&root, "refs", wanted])) {
        let sha = sb_js::trim(&text);
        if !sha.is_empty() {
            let dir = path::join(&[&snapshots, sha]);
            if fsx::exists(&dir) {
                return Some(dir);
            }
        }
    }
    // Several revisions and no usable ref: nothing names which one the driver would load.
    match snapshot_names(&snapshots)?.as_slice() {
        [only] => Some(path::join(&[&snapshots, only])),
        _ => None,
    }
}

/// Whether the weights the driver loads are on disk, complete, and all from one revision.
#[must_use]
pub fn model_weights_present(spec: &LocalModelSpec) -> bool {
    hf_snapshot_dir(spec).is_some_and(|snapshot| snapshot_holds_weights(spec, &snapshot))
}

/// Files that describe a model without being one (`/\.(?:json|txt|md|ya?ml|py)$/iu`).
fn is_metadata(rel: &str) -> bool {
    let Some((_, extension)) = rel.rsplit_once('.') else {
        return false;
    };
    // Under `iu`, the long s folds to `s`.
    let folded = extension.replace('\u{17f}', "s").to_ascii_lowercase();
    matches!(
        folded.as_str(),
        "json" | "txt" | "md" | "yaml" | "yml" | "py"
    )
}

/// The readiness check for one snapshot directory: every file the driver loads, finished.
pub(super) fn snapshot_holds_weights(spec: &LocalModelSpec, snapshot: &str) -> bool {
    let files = files_under(snapshot, 8);
    let named = spec.weight_files.as_deref().unwrap_or_default();
    let complete = |rel: &str| blob_is_complete(&path::join(&[snapshot, rel]));
    if !named.is_empty() {
        // Every named file, in this revision, with its blob finished.
        return named.iter().all(|name| {
            let nested = format!("/{name}");
            files
                .iter()
                .find(|f| f.rel == *name || f.rel.ends_with(&nested))
                .is_some_and(|f| complete(&f.rel))
        });
    }
    // Nothing named: at least one file that is a model rather than a description of one.
    files
        .iter()
        .any(|f| !f.rel.ends_with(".incomplete") && !is_metadata(&f.rel) && complete(&f.rel))
}

/// The local artifacts an install left behind beyond the weights: a repo-shipped model runs
/// from the clone under `src/<id>`.
pub(super) fn install_artifacts_present(spec: &LocalModelSpec) -> bool {
    if spec.install_method.as_deref() != Some("repo") {
        return true;
    }
    let repo = path::join(&[&root_dir(), "src", &spec.id]);
    fsx::exists(&repo) && !files_under(&repo, 2).is_empty()
}
