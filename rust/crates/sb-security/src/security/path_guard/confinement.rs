//! Confinement to the project root, judged where a path really lands.

use std::cell::RefCell;
use std::fs;

use sb_js::path::{self, win32};
use sb_js::{JsError, trim_start};
use sb_rt::{set_immediate, start};

use super::Lru;
use super::lease_redirect::redirect_real_checkout_path;
use super::sensitive_paths::is_sensitive_path;
use crate::re::{fixed, test};
use crate::security::framework_package_path::framework_package_write_refusal;
use crate::security::user_authorized_paths::current_dir;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathValidationResult {
    pub valid: bool,
    pub full_path: String,
    pub error: Option<String>,
    /// Set when an absolute path into the lease's real checkout was rewritten into the lease.
    pub redirected_from: Option<String>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ValidatePathOptions {
    /// Accept a target whose parents do not exist yet, if the deepest ancestor that does is
    /// inside the project.
    pub allow_missing_parents: bool,
    /// The target is about to be written, renamed or deleted: framework packages are refused.
    pub write: bool,
}

/// Which `path` of Node judges a tool's input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathApi {
    Posix,
    Win32,
}

impl PathApi {
    /// `path` itself, the rules of the system this runs on.
    pub fn native() -> Self {
        if cfg!(windows) {
            PathApi::Win32
        } else {
            PathApi::Posix
        }
    }
}

/// The relative path, or why there is none.
pub type NormalizedPath = Result<String, &'static str>;

#[derive(Clone)]
struct RealRoot {
    real: String,
    dev: u64,
    ino: u64,
}

thread_local! {
    static REAL_ROOTS: RefCell<Lru<RealRoot>> = RefCell::new(Lru::new());
}

#[cfg(any(test, feature = "test-hooks"))]
pub(super) fn cached_roots() -> usize {
    REAL_ROOTS.with_borrow(|cache| cache.0.len())
}

fn resolve(parts: &[&str]) -> String {
    path::resolve(parts, current_dir)
}

fn relative(from: &str, to: &str) -> String {
    path::relative(from, to, current_dir)
}

/// The native `realpath`; nothing where it throws.
pub(crate) fn real_path(of: &str) -> Option<String> {
    sb_log::node_fs::canonicalize(of)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

fn leaves(inside: &str, separator: char) -> bool {
    inside == ".."
        || inside
            .strip_prefix("..")
            .is_some_and(|r| r.starts_with(separator))
}

/// A tool's path, made relative to the project root when it is an absolute path inside it.
pub fn normalize_tool_path_input(
    project_path: &str,
    raw_input: &str,
    path_api: PathApi,
) -> NormalizedPath {
    let posix = path_api == PathApi::Posix;
    let cleaned = if posix {
        path::posix::normalize(raw_input)
    } else {
        win32::normalize(raw_input)
    };
    let absolute = if posix {
        path::posix::is_absolute(&cleaned)
    } else {
        win32::is_absolute(&cleaned)
    };
    if !absolute {
        return Ok(cleaned);
    }
    let relative_inside = |root: &str, target: &str| {
        let inside = if posix {
            path::posix::relative(root, target, current_dir)
        } else {
            win32::relative(root, target, current_dir)
        };
        let outside = if posix {
            leaves(&inside, '/') || path::posix::is_absolute(&inside)
        } else {
            leaves(&inside, '\\') || win32::is_absolute(&inside)
        };
        (!outside).then_some(inside)
    };
    let whole = |p: &str| {
        if posix {
            path::posix::resolve(&[p], current_dir)
        } else {
            win32::resolve(&[p], current_dir)
        }
    };
    // Then in the real form, on this platform's own paths only: realpath cannot read a win32
    // path here.
    let inside = relative_inside(&whole(project_path), &whole(&cleaned)).or_else(|| {
        (path_api == PathApi::native())
            .then(|| {
                relative_inside(
                    &realpath_of_nearest(project_path),
                    &realpath_of_nearest(&cleaned),
                )
            })
            .flatten()
    });
    match inside {
        None => Err("Absolute path is outside the project directory"),
        Some(inside) if inside.is_empty() => Ok(".".to_owned()),
        Some(inside) => Ok(inside),
    }
}

fn outside_project_error(project_root: &str) -> String {
    format!(
        "Path resolves outside the project directory ({})",
        resolve(&[project_root])
    )
}

fixed!(ERROR_LABEL, r"^Error:", "");
fixed!(
    OUTSIDE,
    r"^Path resolves outside the project directory\b",
    ""
);
fixed!(
    ABSOLUTE_OUTSIDE,
    r"^Absolute path is outside the project directory\b",
    ""
);
fixed!(REQUIRED, r"^Path is required\b", "");
fixed!(
    INVALID_CHARACTERS,
    r"^Path contains invalid characters\b",
    ""
);
fixed!(NO_PARENT, r"^Parent directory does not exist\b", "");
fixed!(
    SENSITIVE,
    r"^Access to sensitive files is not permitted\b",
    ""
);
fixed!(
    FRAMEWORK,
    r"^\S+ is inside the \S+ framework package, which agents do not write\b",
    ""
);

/// Whether a tool's failure text is this guard refusing the target the call named.
pub fn is_path_target_refusal(text: &str) -> Result<bool, JsError> {
    let refusal = if test(&ERROR_LABEL, text)? {
        trim_start(text.strip_prefix("Error:").unwrap_or(text))
    } else {
        text
    };
    for pattern in [
        &OUTSIDE,
        &ABSOLUTE_OUTSIDE,
        &REQUIRED,
        &INVALID_CHARACTERS,
        &NO_PARENT,
        &SENSITIVE,
        &FRAMEWORK,
    ] {
        if test(pattern, refusal)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Where a tool given `raw_path` will land, relative to the root and `/`-separated, or nothing
/// when that is the root itself or outside it.
pub fn project_relative_target(project_root: &str, raw_path: &str) -> Option<String> {
    let spelled = raw_path.replace('\\', "/");
    let redirected = redirect_real_checkout_path(project_root, &spelled);
    let target = resolve(&[project_root, redirected.as_deref().unwrap_or(&spelled)]);
    let forms = [
        (resolve(&[project_root]), target.clone()),
        (
            realpath_of_nearest(project_root),
            realpath_of_nearest(&target),
        ),
    ];
    forms.iter().find_map(|(root, full)| {
        let rel = relative(root, full);
        let inside = !rel.is_empty() && !leaves(&rel, path::SEP) && !path::is_absolute(&rel);
        inside.then(|| rel.replace(path::SEP, "/"))
    })
}

/// The real path of `p`, or of its nearest existing ancestor with the rest re-attached.
fn realpath_of_nearest(p: &str) -> String {
    let mut rest: Vec<String> = Vec::new();
    let mut current = resolve(&[p]);
    loop {
        if let Some(real) = real_path(&current) {
            let mut parts = vec![real.as_str()];
            parts.extend(rest.iter().rev().map(String::as_str));
            return path::join(&parts);
        }
        let parent = path::dirname(&current);
        if parent == current {
            return resolve(&[p]);
        }
        rest.push(path::basename(&current).to_owned());
        current = parent;
    }
}

/// What a disk call found, a loop turn after it was asked for: as `await` of `fs/promises` has
/// it. Calls that check paths side by side go on in the order that gives.
async fn after_a_turn<T>(found: T) -> T {
    set_immediate().await;
    found
}

/// The real path of the root, cached while the root names the same directory. `None` where
/// the original throws: the root does not exist.
async fn resolve_real_root(project_root: String) -> Option<String> {
    let current = after_a_turn(fs::metadata(sb_log::node_fs::named(&project_root))).await;
    let Ok(current) = current else {
        REAL_ROOTS.with_borrow_mut(|cache| cache.0.remove(&project_root));
        return None;
    };
    let Ok((dev, ino)) = sb_log::node_fs::identity(&current, &project_root) else {
        REAL_ROOTS.with_borrow_mut(|cache| cache.0.remove(&project_root));
        return None;
    };
    if let Some(cached) = REAL_ROOTS.with_borrow_mut(|cache| cache.get(&project_root))
        && cached.dev == dev
        && cached.ino == ino
    {
        return Some(cached.real);
    }
    let real = after_a_turn(real_path(&project_root)).await?;
    let entry = RealRoot {
        real: real.clone(),
        dev,
        ino,
    };
    REAL_ROOTS.with_borrow_mut(|cache| cache.set(&project_root, entry));
    Some(real)
}

/// `candidate` is `root` or under it; a root that ends in the separator included.
fn is_inside_or_equal(root: &str, candidate: &str) -> bool {
    candidate == root
        || if root.ends_with(path::SEP) {
            candidate.starts_with(root)
        } else {
            candidate.starts_with(&format!("{root}{}", path::SEP))
        }
}

/// `start` or its nearest existing ancestor, the filesystem root included, with its real path.
async fn deepest_existing_ancestor(from: String) -> Option<(String, String)> {
    let mut current = from;
    loop {
        if let Some(real) = after_a_turn(real_path(&current)).await {
            return Some((current, real));
        }
        let parent = resolve(&[&current, ".."]);
        if parent == current {
            return None;
        }
        current = parent;
    }
}

fn refused(full_path: String, error: String) -> PathValidationResult {
    PathValidationResult {
        valid: false,
        full_path,
        error: Some(error),
        redirected_from: None,
    }
}

/// Resolve a path against the project root and say whether a tool may reach it: links are
/// followed, the result must be inside the root, and sensitive files are refused.
pub async fn validate_path(
    project_root: &str,
    relative_path: &str,
    options: ValidatePathOptions,
) -> Result<PathValidationResult, JsError> {
    if relative_path.is_empty() {
        return Ok(refused(String::new(), "Path is required".to_owned()));
    }
    if relative_path.contains('\0') {
        let error = "Path contains invalid characters".to_owned();
        return Ok(refused(String::new(), error));
    }

    // The real checkout's path names the lease's twin.
    let redirected = redirect_real_checkout_path(project_root, relative_path);
    let redirected_from = redirected.is_some().then(|| relative_path.to_owned());
    let relative_path = redirected.as_deref().unwrap_or(relative_path);

    let raw_full_path = resolve(&[project_root, relative_path]);

    let Some(real_root) = start(resolve_real_root(project_root.to_owned())).await else {
        let error = "Project root does not exist".to_owned();
        return Ok(refused(raw_full_path, error));
    };

    // `real_full_path` is what the caller gets; `real_target` is where it lands in real form,
    // which containment is judged on.
    let (real_full_path, real_target) = match after_a_turn(real_path(&raw_full_path)).await {
        Some(real) => (real.clone(), real),
        None => {
            // A target that is not there yet: judge its parent.
            let parent_dir = resolve(&[&raw_full_path, ".."]);
            match after_a_turn(real_path(&parent_dir)).await {
                Some(real_parent) => {
                    if real_parent != real_root
                        && !real_parent.starts_with(&format!("{real_root}{}", path::SEP))
                    {
                        let error = outside_project_error(project_root);
                        return Ok(refused(raw_full_path, error));
                    }
                    let target = path::join(&[&real_parent, path::basename(&raw_full_path)]);
                    (raw_full_path.clone(), target)
                }
                None => {
                    let from = resolve(&[&raw_full_path, ".."]);
                    let ancestor = start(deepest_existing_ancestor(from)).await;
                    let Some((found, real)) =
                        ancestor.filter(|(_, real)| is_inside_or_equal(&real_root, real))
                    else {
                        let error = outside_project_error(project_root);
                        return Ok(refused(raw_full_path, error));
                    };
                    if !options.allow_missing_parents {
                        let error = "Parent directory does not exist".to_owned();
                        return Ok(refused(raw_full_path, error));
                    }
                    let target = path::join(&[&real, &relative(&found, &raw_full_path)]);
                    (raw_full_path.clone(), target)
                }
            }
        }
    };

    if !is_inside_or_equal(&real_root, &real_target) {
        let error = outside_project_error(project_root);
        return Ok(refused(real_full_path, error));
    }

    // A new file in both forms, the one it is written through and the one it lands at.
    if is_sensitive_path(&real_full_path)?
        || (real_target != real_full_path && is_sensitive_path(&real_target)?)
    {
        let error = "Access to sensitive files is not permitted".to_owned();
        return Ok(refused(real_full_path, error));
    }

    // Judged where the write lands as well as how it was spelled.
    if options.write {
        for rel in [
            relative(&resolve(&[project_root]), &raw_full_path),
            relative(&real_root, &real_target),
        ] {
            if let Some(refusal) = framework_package_write_refusal(&rel)? {
                return Ok(refused(real_full_path, refusal));
            }
        }
    }

    Ok(PathValidationResult {
        valid: true,
        full_path: real_full_path,
        error: None,
        redirected_from,
    })
}
