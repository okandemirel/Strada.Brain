//! `agents/multi/system-owned-path.ts`: whether a file the agent deleted in its workspace was
//! the system's own.

use std::fs;
use std::io::Write;

use hashlink::LinkedHashSet;
use sb_js::{path, to_lower_case, trim};
use sb_security::security::framework_package_path::{
    is_framework_package_path, is_unity_manifest_path, strada_manifest_change_refusal,
};
pub use sb_values::campaign::scope_types::ACCEPTANCE_DIR;
use sb_verify::agents::autonomy::built_as_specified::is_scaffolding_scene;

use super::git::params;
use super::workspace_lease_manager::WorkspaceCommandRunner;
use crate::agents::orchestrator::find_module_twin;
use crate::error::Result;
use crate::fsx;
use crate::re::{fixed, test};

/// Every path a lease commit ever wrote into this project, one per line.
pub const LEASE_WRITTEN_LEDGER: &str = ".strada/lease-written.log";

pub fn read_lease_ledger(source_root: &str) -> Option<LinkedHashSet<String>> {
    let file = path::join(&[source_root, LEASE_WRITTEN_LEDGER]);
    let text = fsx::read_text(&file).ok()?;
    let mut known = LinkedHashSet::new();
    for line in text.split('\n').map(trim).filter(|l| !l.is_empty()) {
        if !known.contains(line) {
            known.insert(line.to_owned());
        }
    }
    Some(known)
}

pub fn append_lease_ledger(source_root: &str, rels: &[String]) {
    if rels.is_empty() {
        return;
    }
    let file = path::join(&[source_root, LEASE_WRITTEN_LEDGER]);
    let known = read_lease_ledger(source_root).unwrap_or_default();
    let fresh: Vec<String> = rels
        .iter()
        .map(|r| r.replace('\\', "/"))
        .filter(|r| !known.contains(r))
        .collect();
    if fresh.is_empty() && !known.is_empty() {
        return;
    }
    // A ledger that cannot be written leaves the history rule in force.
    if fsx::make_dirs(&path::dirname(&file)).is_err() {
        return;
    }
    let text: String = fresh.iter().map(|r| format!("{r}\n")).collect();
    let _ = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&file)
        .and_then(|mut out| out.write_all(text.as_bytes()));
}

fn same_bytes(a: &str, b: &str) -> bool {
    matches!((fs::read(a), fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

// Subjects the campaign and the lease watchdog write.
fixed!(
    SYSTEM_COMMIT_SUBJECT,
    r"^campaign:|salvaged from lease|auto-watchdog",
    "i"
);

/// `SYSTEM_COMMIT_SUBJECT_RE.test(subject)`.
pub fn is_system_commit_subject(subject: &str) -> std::result::Result<bool, sb_js::JsError> {
    test(&SYSTEM_COMMIT_SUBJECT, subject)
}

fixed!(META_SUFFIX, r"\.meta$", "i");
fixed!(UNITY_SUFFIX, r"\.unity$", "i");
fixed!(CS_SUFFIX, r"\.cs$", "i");
fixed!(UNDER_ASSETS, r"^Assets\/", "i");
fixed!(
    UNDER_CANONICAL,
    r"^Assets\/(Modules|Editor|Tests|Plugins)\/",
    "i"
);

/// A reason the deletion may be applied, or nothing to leave the file in place.
pub async fn system_owned_deletion_reason(
    run: WorkspaceCommandRunner,
    source_root: String,
    rel: String,
) -> Result<Option<String>> {
    // The suffix is five ASCII letters in either case.
    let bare = if test(&META_SUFFIX, &rel)? {
        sb_js::slice16(&rel, 0, Some(-5)).into_owned()
    } else {
        rel.clone()
    };
    // A check the campaign judges the worker by is never the worker's to delete.
    if is_system_owned_check_path(&bare, Some(&source_root)) {
        return Ok(None);
    }
    // Nor is a file in a Strada framework package.
    if is_framework_package_path(&bare)? {
        return Ok(None);
    }
    // Nor a manifest that still points Unity at one.
    if is_unity_manifest_path(&bare)? {
        let text = fsx::read_text(&path::join(&[&source_root, &bare])).ok();
        if strada_manifest_change_refusal(text.as_deref(), None)?.is_some_and(|r| !r.is_empty()) {
            return Ok(None);
        }
    }
    let ledger = read_lease_ledger(&source_root);
    // Present but unreadable: nothing that depends on it may call a file the system's.
    let ledger_unreadable =
        ledger.is_none() && fsx::exists(&path::join(&[&source_root, LEASE_WRITTEN_LEDGER]));
    // The scaffolding rule is about scenes.
    if test(&UNITY_SUFFIX, &bare)? && is_scaffolding_scene(&bare)? {
        return Ok(Some(
            "scaffolding scene by the delivery gate's own rule".to_owned(),
        ));
    }
    // A loose script the framework-paths wall calls non-canonical, with a twin in a module.
    let normalized = bare.replace('\\', "/");
    if test(&CS_SUFFIX, &normalized)?
        && test(&UNDER_ASSETS, &normalized)?
        && !test(&UNDER_CANONICAL, &normalized)?
        && let Some(twin) = find_module_twin(&source_root, &normalized).filter(|t| !t.is_empty())
    {
        if same_bytes(
            &path::join(&[&source_root, &bare]),
            &path::join(&[&source_root, &twin]),
        ) {
            return Ok(Some(format!(
                "loose duplicate of {twin} by the framework-paths rule's own definition"
            )));
        }
        if ledger.as_ref().is_some_and(|l| l.contains(&normalized)) {
            return Ok(Some(format!(
                "loose duplicate of {twin} by the framework-paths rule's own definition (written by a lease)"
            )));
        }
    }
    if ledger_unreadable {
        return Ok(None);
    }
    // With a ledger, the history rule needs the ledger to agree.
    if ledger
        .as_ref()
        .is_some_and(|l| !l.contains(&normalized) && !l.contains(&rel.replace('\\', "/")))
    {
        return Ok(None);
    }
    let asked = run(params(
        &["log", "--format=%s", "--", &rel],
        &source_root,
        15_000.0,
    ));
    let Ok(log) = asked.await else {
        return Ok(None);
    };
    if log.exit_code != 0 {
        return Ok(None);
    }
    let subjects: Vec<&str> = log
        .stdout
        .split('\n')
        .map(trim)
        .filter(|s| !s.is_empty())
        .collect();
    if subjects.is_empty() {
        return Ok(None);
    }
    for subject in &subjects {
        // A test that runs out of stack is caught with the rest.
        if !is_system_commit_subject(subject).unwrap_or(false) {
            return Ok(None);
        }
    }
    Ok(Some(format!(
        "every commit that touched it was the system's own ({})",
        subjects.len()
    )))
}

/// Whether `file` is one of the campaign's acceptance checks: the folder, a file under it, or
/// the folder's `.meta`. With `project_root` it is also judged by its real name against the
/// root's real name.
pub fn is_system_owned_check_path(file: &str, project_root: Option<&str>) -> bool {
    if file.is_empty() {
        return false;
    }
    if path::is_absolute(file) {
        if runs_through_acceptance_dir(file)
            || runs_through_acceptance_dir(&realpath_of_nearest(file))
        {
            return true;
        }
    } else if inside_acceptance_dir(file) {
        return true;
    }
    let Some(project_root) = project_root else {
        return false;
    };
    let full = fsx::resolve(&[project_root, file]);
    let roots = [
        fsx::resolve(&[project_root]),
        realpath_of_nearest(project_root),
    ];
    let fulls = [full.clone(), realpath_of_nearest(&full)];
    roots.iter().any(|root| {
        fulls
            .iter()
            .any(|candidate| inside_acceptance_dir(&fsx::relative(root, candidate)))
    })
}

fixed!(DRIVE, r"^[A-Za-z]:", "");

/// The folder's two segments, lower-cased.
fn acceptance_segments() -> [String; 2] {
    let lower = to_lower_case(ACCEPTANCE_DIR);
    let (top, folder) = lower.split_once('/').unwrap_or((&lower, ""));
    [top.to_owned(), folder.to_owned()]
}

fn inside_acceptance_dir(project_relative: &str) -> bool {
    if project_relative.is_empty()
        || path::is_absolute(project_relative)
        || test(&DRIVE, project_relative).unwrap_or(false)
    {
        return false;
    }
    let spelled = to_lower_case(&path::posix::normalize(
        &project_relative.replace('\\', "/"),
    ));
    let segments: Vec<&str> = spelled
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let [top, folder] = acceptance_segments();
    if segments.first() != Some(&top.as_str()) {
        return false;
    }
    segments.get(1) == Some(&folder.as_str())
        || (segments.len() == 2 && segments.get(1) == Some(&format!("{folder}.meta").as_str()))
}

fn runs_through_acceptance_dir(absolute: &str) -> bool {
    let spelled = format!(
        "{}/",
        to_lower_case(&path::posix::normalize(&absolute.replace('\\', "/")))
    );
    let folder = format!("/{}", acceptance_segments().join("/"));
    spelled.contains(&format!("{folder}/")) || spelled.ends_with(&format!("{folder}.meta/"))
}

/// The real path of `p`, or of its nearest existing ancestor with the rest re-attached.
fn realpath_of_nearest(p: &str) -> String {
    let mut rest: Vec<String> = Vec::new();
    let mut current = fsx::resolve(&[p]);
    loop {
        if let Some(real) = fsx::real_path(&current) {
            let mut parts = vec![real.as_str()];
            parts.extend(rest.iter().rev().map(String::as_str));
            return path::join(&parts);
        }
        let parent = path::dirname(&current);
        if parent == current {
            return fsx::resolve(&[p]);
        }
        rest.push(path::basename(&current).to_owned());
        current = parent;
    }
}
