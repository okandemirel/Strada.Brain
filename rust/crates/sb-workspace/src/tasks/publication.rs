//! `tasks/publication.ts`: what a workspace lease commit actually delivered to the project.

use std::fs;

use hashlink::LinkedHashSet;
use sb_js::number::number_to_string;
use sb_js::{JsError, path};

use crate::agents::multi::derived_build_output::is_derived_build_output;
use crate::re::{fixed, test};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LeaseCommitResult {
    pub written: Option<Vec<String>>,
    pub conflicts: Option<Vec<String>>,
    pub removed: Option<Vec<String>>,
    pub failed: Option<Vec<String>>,
    /// How many of the conflicted files were preserved outside the lease.
    pub quarantined: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublicationVerdict {
    /// Set when work the run made did NOT reach the project: not a success.
    pub loss: Option<String>,
    /// Set when something is worth saying and the publication still stands.
    pub note: Option<String>,
}

// Output the recorder still leaves unmarked. LEGACY: the rule is the recorder's own marker.
fixed!(
    RECORDING_ARTIFACT,
    r"^(?:playmode-last\.json|playthrough-verdict\.json|frame[-_]?\d+\.(?:png|jpg)|capture-manifest\.json)$",
    "i"
);

pub fn is_recording_artifact(rel: &str) -> Result<bool, JsError> {
    let parts: Vec<&str> = rel.split(['/', '\\']).collect();
    Ok(parts.first() == Some(&"Recordings")
        && parts.len() >= 3
        && test(&RECORDING_ARTIFACT, parts.last().copied().unwrap_or(""))?)
}

/// The file Strada.MCP's recorder writes into every capture directory it owns.
const RECORDER_MARKER: &str = ".strada-recording";

/// Which of these conflicted paths are a recorder's own output: a file directly inside a
/// directory under `Recordings/` that holds the recorder's marker, as a regular file, in the
/// lease the run wrote.
pub fn recorder_output_in(lease_path: &str, conflicts: &[String]) -> LinkedHashSet<String> {
    let mut owned = LinkedHashSet::new();
    for rel in conflicts {
        let parts: Vec<&str> = rel.split(['/', '\\']).collect();
        if parts.first() != Some(&"Recordings") || parts.len() < 3 || parts.contains(&"..") {
            continue;
        }
        let marker = path::join(&[lease_path, &path::dirname(rel), RECORDER_MARKER]);
        if fs::symlink_metadata(marker).is_ok_and(|m| m.is_file()) && !owned.contains(rel) {
            owned.insert(rel.clone());
        }
    }
    owned
}

/// At most this many file names in a message a person reads.
const NAMED: usize = 8;

fn named(files: &[String]) -> String {
    files
        .iter()
        .take(NAMED)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// `recorder_output` is the conflicted paths a recorder claimed ([`recorder_output_in`]),
/// judged as the run's own recordings.
pub fn judge_publication(
    raw: &LeaseCommitResult,
    recorder_output: Option<&LinkedHashSet<String>>,
) -> Result<PublicationVerdict, JsError> {
    let written = raw.written.as_deref().unwrap_or_default();
    let conflicts = raw.conflicts.as_deref().unwrap_or_default();
    let removed = raw.removed.as_deref().unwrap_or_default();
    let failed = raw.failed.as_deref().unwrap_or_default();
    let loss = |text: String| {
        Ok(PublicationVerdict {
            loss: Some(text),
            note: None,
        })
    };
    let note = |text: String| {
        Ok(PublicationVerdict {
            loss: None,
            note: Some(text),
        })
    };

    // Could not be written at all: the strongest loss, named first.
    if !failed.is_empty() {
        return loss(format!(
            "{} file(s) the run changed could not be written into the project: {}",
            failed.len(),
            named(failed)
        ));
    }
    // A conflict that could not be preserved exists only inside the lease.
    let count = conflicts.len() as f64;
    let unpreserved = count - raw.quarantined.unwrap_or(count);
    if unpreserved > 0.0 {
        return loss(format!(
            "{} of {} conflicted file(s) exist ONLY in the workspace — they could not be preserved",
            number_to_string(unpreserved),
            conflicts.len()
        ));
    }
    // Any conflict is a change that did not land, except output the toolchain regenerates.
    if !conflicts.is_empty() {
        let mut lost = Vec::new();
        for file in conflicts {
            if !is_derived_build_output(file)?
                && !is_recording_artifact(file)?
                && !recorder_output.is_some_and(|owned| owned.contains(file))
            {
                lost.push(file.clone());
            }
        }
        if lost.is_empty() {
            return note(format!(
                "{} generated file(s) conflicted and were kept aside — the project writes these for itself \
                 (build output, or this run's own recordings), so nothing the run authored was lost: {}",
                conflicts.len(),
                named(conflicts)
            ));
        }
        let published = if written.is_empty() {
            String::new()
        } else {
            format!(" ({} other file(s) did publish)", written.len())
        };
        return loss(format!(
            "{} file(s) the run changed did not reach the project — they conflicted with changes made outside the \
             workspace and were kept aside: {}{published}",
            lost.len(),
            named(&lost)
        ));
    }
    // Declined deletions are disclosed, not a failure.
    if !removed.is_empty() {
        return note(format!(
            "{} deletion(s) were NOT applied — the project keeps these files: {}. \
             A commit never deletes files the system did not author; if they must go, say so in your report instead of deleting them again.",
            removed.len(),
            named(removed)
        ));
    }
    Ok(PublicationVerdict::default())
}
