//! Who owns a lease: the claim beside it, the owner record inside it, and the process they name.

use sb_js::json::{self, Value};
use sb_js::{DepthGuard, path, template_string, to_lower_case, trim};

use sb_js::number::to_number;

use crate::fsx;

/// The ownership sidecar written into every lease dir at acquire: the only cross-process signal
/// for "this lease belongs to a live process".
pub(super) const LEASE_OWNER_FILE: &str = ".strada-lease-owner.json";

/// The pre-seed claim, a sibling of the workspace, written before anything populates it.
const LEASE_CLAIM_SUFFIX: &str = ".claim.json";

pub(super) fn lease_claim_path(lease_path: &str) -> String {
    format!("{lease_path}{LEASE_CLAIM_SUFFIX}")
}

/// `Number(value)` of a parsed JSON value.
fn number_of(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Null => 0.0,
        other => template_string(other, &mut DepthGuard::new(1000))
            .map_or(f64::NAN, |text| to_number(&text)),
    }
}

fn read_json(file: &str) -> Option<Value> {
    json::parse(&fsx::read_text(file).ok()?).ok()
}

fn owner_file_records_live_pid(file: &str) -> bool {
    let Some(raw) = read_json(file) else {
        return false;
    };
    let pid = raw.get("pid").map_or(f64::NAN, number_of);
    // `process.kill` takes a 32-bit pid and throws on anything else.
    if pid.fract() != 0.0 || pid <= 0.0 || pid > f64::from(i32::MAX) {
        return false;
    }
    process_is_there(pid as i32)
}

#[cfg(windows)]
fn process_is_there(pid: i32) -> bool {
    sb_log::node_process::kill(pid, 0).is_ok()
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn process_is_there(pid: i32) -> bool {
    // SAFETY: signal 0 sends nothing; the call takes no pointer.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// The project a lease was taken for, when its owner record says.
pub(super) fn lease_owner_project(lease_path: &str) -> Option<String> {
    let files = [
        path::join(&[lease_path, LEASE_OWNER_FILE]),
        lease_claim_path(lease_path),
    ];
    files.iter().find_map(|file| {
        let root = read_json(file)?.get("projectRoot")?.as_str()?.clone();
        (!root.is_empty()).then(|| root.to_string_lossy())
    })
}

/// True when the pid recorded in a lease's owner sidecar, or in its claim, is still running.
pub(super) fn lease_owner_alive(lease_path: &str) -> bool {
    owner_file_records_live_pid(&path::join(&[lease_path, LEASE_OWNER_FILE]))
        || owner_file_records_live_pid(&lease_claim_path(lease_path))
}

pub(super) fn salvage_key(lease_root: &str, project_root: &str) -> String {
    format!(
        "{}\u{0}{}",
        fsx::resolve(&[lease_root]),
        fsx::resolve(&[project_root])
    )
}

pub(super) fn slugify_segment(value: &str) -> String {
    let normalized = to_lower_case(trim(value));
    let slug = normalized
        .split(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit())
        .filter(|run| !run.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        "workspace".to_owned()
    } else {
        slug
    }
}
