//! `agents/multi/kept-lease.ts`: a lease kept for salvage keeps the work, not the engine's
//! caches.

use std::fs;

use sb_js::path;
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::common::path_containment::{NATIVE, is_strictly_inside};

use super::lease_copy_excludes::{process_env, workspace_copy_excludes};
use crate::error::Result;
use crate::fsx;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptLease {
    pub path: String,
    pub lease_root: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShedResult {
    pub removed: Vec<String>,
    /// Why nothing was removed, when nothing was.
    pub skipped: Option<String>,
}

/// Remove the named engine directories from a kept lease; without `names`, those of the
/// copy-exclude list. Never follows a symlink, never touches a name that is not a single path
/// segment, and skips the lease entirely while a Unity editor may still hold it open.
pub fn shed_kept_lease(lease: &KeptLease, names: Option<&[String]>) -> Result<ShedResult> {
    let defaults;
    let names = match names {
        Some(names) => names,
        None => {
            defaults = workspace_copy_excludes(&process_env);
            &defaults
        }
    };
    let skipped = |why: String| {
        Ok(ShedResult {
            removed: Vec::new(),
            skipped: Some(why),
        })
    };
    if !is_strictly_inside(&lease.lease_root, &lease.path, &NATIVE) {
        return skipped(format!(
            "the lease {} is not under its lease root",
            lease.path
        ));
    }
    if fsx::exists(&path::join(&[&lease.path, "Temp", "UnityLockfile"])) {
        return skipped(
            "a Unity editor may still have the lease open (Temp/UnityLockfile)".to_owned(),
        );
    }
    let mut removed = Vec::new();
    for name in names {
        if name.is_empty() || name == "." || name == ".." || name.contains(['\\', '/']) {
            continue;
        }
        let target = path::join(&[&lease.path, name]);
        // Not there, a file, or a link: left alone.
        if !fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        fsx::remove_tree(&target)?;
        removed.push(name.clone());
    }
    Ok(ShedResult {
        removed,
        skipped: None,
    })
}

/// Log a lease kept for salvage, then drop its engine caches.
pub fn keep_lease_for_salvage(lease: &KeptLease, message: &str, fields: Meta) {
    let shed = shed_kept_lease(lease, None).unwrap_or_else(|error| ShedResult {
        removed: Vec::new(),
        skipped: Some(error.to_string()),
    });
    let mut meta = fields;
    meta.insert("cachesDropped", MetaValue::from(shed.removed));
    if let Some(skipped) = shed.skipped.filter(|why| !why.is_empty()) {
        meta.insert("cachesKept", skipped);
    }
    // A log call never fails its caller, which runs this while cleaning up.
    let _ = get_logger_safe().error(message, Some(meta));
}
