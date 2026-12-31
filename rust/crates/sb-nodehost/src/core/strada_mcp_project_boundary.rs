//! `core/strada-mcp-project-boundary.ts`: how two spellings of a path compare, and what happens
//! to a `projectPath` argument that leaves the run's project.

use sb_js::json::{Object, Value};
use sb_js::path::{dirname, join, resolve};
use sb_js::{JsString, to_lower_case};
use sb_log::runtime_paths::safe_current_working_directory;
use sb_rt::common::path_containment::{NATIVE, is_at_or_inside};

fn cwd() -> String {
    safe_current_working_directory("/")
}

fn resolved(path: &str) -> String {
    resolve(&[path], cwd)
}

/// The path as the filesystem knows it: links in every existing ancestor resolved, the missing
/// remainder appended.
pub fn canonical_path(path: &str) -> String {
    let absolute = resolved(path);
    let mut existing = absolute;
    let mut remainder = String::new();
    while !std::path::Path::new(&existing).exists() {
        let parent = dirname(&existing);
        if parent == existing {
            break;
        }
        // `existing.slice(parent.length)`: the parent is a prefix of the child.
        let tail = existing.strip_prefix(parent.as_str()).unwrap_or_default();
        remainder = join(&[tail, &remainder]);
        existing = parent;
    }
    let canonical = sb_log::node_fs::canonicalize(&existing)
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
        .unwrap_or(existing);
    if remainder.is_empty() {
        canonical
    } else {
        join(&[&canonical, &remainder])
    }
}

/// `process.platform`.
pub fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// The canonical path folded for comparison on case-insensitive platforms.
pub fn path_key(path: &str) -> String {
    path_key_on(path, node_platform())
}

pub fn path_key_on(path: &str, platform: &str) -> String {
    let canonical = canonical_path(path);
    if platform == "win32" || platform == "darwin" {
        to_lower_case(&canonical)
    } else {
        canonical
    }
}

fn within(path: &str, root: &str) -> bool {
    is_at_or_inside(&path_key(root), &path_key(path), &NATIVE)
}

/// What a `projectPath` outside the run's project becomes.
#[derive(Clone, Debug, PartialEq)]
pub enum Escape {
    Redirect { redirect: String, note: String },
    Refuse { refuse: JsString },
}

fn refusal(requested: &JsString, project: &str, why: &str) -> Escape {
    let mut refuse = JsString::from("projectPath ");
    refuse.push(requested);
    refuse.push_str(&format!(
        " is outside this run's project ({project}). {why} \
         Unity tools run only against the project this run was given. \
         Omit projectPath — the run's own project is the default."
    ));
    Escape::Refuse { refuse }
}

/// `projectPathEscape(input, context)`.
pub fn project_path_escape(
    input: &Object,
    project_path: &str,
    source_project_path: Option<&str>,
) -> Option<Escape> {
    let requested = match input.get("projectPath") {
        Some(Value::String(s)) => JsString::from_units(sb_js::trim_units(s.units()).to_vec()),
        _ => JsString::new(),
    };
    if requested.is_empty() || project_path.is_empty() {
        return None;
    }
    let target = canonical_path(&requested.to_string_lossy());
    let own = resolved(project_path);
    if within(&target, &own) {
        return None;
    }
    let real = source_project_path
        .filter(|s| !s.is_empty())
        .map(canonical_path);
    let Some(real) = real.filter(|real| within(&target, real)) else {
        return Some(refusal(&requested, project_path, ""));
    };
    let target_len = sb_js::len16(&target);
    let real_len = sb_js::len16(&real);
    let redirect = if target_len == real_len {
        own.clone()
    } else {
        let start = i64::try_from(real_len).unwrap_or(i64::MAX);
        join(&[&own, &sb_js::slice16(&target, start, None)])
    };
    if !within(&redirect, &own) {
        return Some(refusal(
            &requested,
            project_path,
            &format!(
                "(that path is the real checkout, but its twin in the lease, {redirect}, resolves outside the lease through a link.)"
            ),
        ));
    }
    let mut note = String::from("[projectPath ");
    note.push_str(&requested.to_string_lossy());
    note.push_str(&format!(
        " is the real checkout; this run works in a leased copy of it, so the call \
         ran against {redirect} — the tree WITH this run's edits. Omit projectPath: the run's own project \
         is the default.]"
    ));
    Some(Escape::Redirect { redirect, note })
}
