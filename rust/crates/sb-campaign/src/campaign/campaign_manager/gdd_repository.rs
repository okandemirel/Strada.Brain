//! The design documents on disk: where they may be written and read, how they are named, how
//! one is quoted.

use sb_js::path::{basename, dirname, extname, is_absolute, join};
use sb_js::{JsError, JsString};
use sb_log::runtime_paths::Env;
use sb_security::security::path_guard::project_relative_target;
use sha2::{Digest, Sha256};

use crate::campaign::campaign_planner::quote_is_about;
use crate::re::{Rx, js_regex};
use crate::units::{js, sl, units};

js_regex!(
    GDD_NAME,
    r"(?:gdd|game[ _-]?design[ _-]?doc)[^/\\]*\.md$",
    "i"
);
js_regex!(
    DRAFTED_GDD_PATH,
    r#"(?:^|[\s"'`(*])((?:[\w.-]+[/\\])*[\w.-]+\.md)(?=$|[\s"'`)*,.:;])"#,
    "gi"
);
// Directories that hold what a project has FINISHED with.
js_regex!(
    ARCHIVED_DIR,
    r"(?:^|\/)(?:archive[ds]?|old|deprecated|backup|attic|superseded|history|previous|_archive)(?:\/)",
    "i"
);
js_regex!(
    DERIVATIVE_DOC,
    r"(?:^|[^a-z0-9])(?:audit|analysis|checklist|traceability|summary|report|review|status|notes?|plan|manifest|backlog|coverage|gap|todo|matrix|index|baseline)(?:[^a-z0-9]|$)",
    "i"
);
js_regex!(MD_TAIL, r"\.md$", "i");
js_regex!(GDD_MARKER, r"gdd|game[ _-]?design[ _-]?doc(?:ument)?", "i");
js_regex!(LEADING_SEPARATORS, r"^[ _-]+", "");
js_regex!(SEPARATORS, r"[ _-]+", "");
js_regex!(BLANK_LINES, r"\n\s*\n", "");
js_regex!(HEADING_ONLY, r"^\s{0,3}#{1,6}\s[^\n]*$", "");
js_regex!(URL, r"^[a-z][a-z0-9+.-]*:\/\/", "i");
js_regex!(HOME_PREFIX, r"^~[\\/]", "");
js_regex!(DRIVE_PREFIX, r"^[a-z]:[\\/]", "i");

/// A markdown file whose name says it is a game design document.
pub(crate) fn is_gdd_name(name: &str) -> Result<bool, JsError> {
    GDD_NAME.test(&units(name))
}

/// Every project-relative markdown path in a draft's result, in order.
pub(crate) fn drafted_gdd_paths(output: &JsString) -> Result<Vec<JsString>, JsError> {
    let text = output.units();
    Ok(DRAFTED_GDD_PATH
        .all(text)?
        .iter()
        .filter_map(|m| m.group(text, 1).map(|g| js(g.to_vec())))
        .collect())
}

/// How far a file's NAME is from being the design document itself.
pub fn gdd_name_distance(rel: &str) -> Result<f64, JsError> {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    let stem = MD_TAIL.sub(&units(file), "")?;
    let Some(marker) = GDD_MARKER.exec(&stem)? else {
        return Ok(99.0);
    };
    let matched = marker.group(&stem, 0).map_or(0, <[u16]>::len);
    let after = LEADING_SEPARATORS.sub(sl(&stem, marker.index + matched, stem.len()), "")?;
    let extra_tokens = if after.is_empty() {
        0
    } else {
        SEPARATORS
            .split(&after)?
            .into_iter()
            .filter(|t| !t.is_empty())
            .count()
    };
    let in_subfolder = if rel.split('/').count() - 1 > 1 { 2 } else { 0 };
    // AN ARCHIVE IS NOT WHERE THE LIVE DESIGN LIVES.
    let archived = if ARCHIVED_DIR.test(&units(rel))? {
        20
    } else {
        0
    };
    let derivative = if DERIVATIVE_DOC.test(&stem)? { 10 } else { 0 };
    Ok((extra_tokens + in_subfolder + archived + derivative) as f64)
}

/// How many symlinks a GDD path may go through before we call it a loop.
const MAX_GDD_LINK_HOPS: usize = 8;

fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `readlinkSync(path)`. Windows' `std` gives an absolute target as `\\?\C:\...`, libuv as `C:\...`.
pub(crate) fn read_link(path: &str) -> std::io::Result<String> {
    let target = std::fs::read_link(path)?.to_string_lossy().into_owned();
    if !cfg!(windows) {
        return Ok(target);
    }
    Ok(match target.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => target.strip_prefix(r"\\?\").unwrap_or(&target).to_owned(),
    })
}

fn real_path(path: &str) -> Option<String> {
    sb_log::node_fs::canonicalize(path)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// Whether `rel`, as a place to WRITE inside `project_root`, stays inside it: the leaf is
/// resolved too, a dangling link is judged where it points, and a loop fails closed.
pub(crate) fn path_is_inside_project(project_root: &str, rel: &str) -> bool {
    inside_project(project_root, rel).unwrap_or(false)
}

fn inside_project(project_root: &str, rel: &str) -> Option<bool> {
    let root = real_path(project_root)?;
    let mut target = join(&[project_root, rel]);
    for _ in 0..=MAX_GDD_LINK_HOPS {
        // Walk up to the nearest path that exists, remembering what hung below.
        let mut probe = target.clone();
        let mut tail: Vec<String> = Vec::new();
        let mut dangling: Option<String> = None;
        while !std::path::Path::new(&probe).exists() {
            // Not a link and not there: an ordinary missing path, walk up.
            if std::fs::symlink_metadata(&probe).is_ok_and(|m| m.file_type().is_symlink()) {
                dangling = Some(probe.clone());
                break;
            }
            tail.insert(0, basename(&probe).to_owned());
            let up = dirname(&probe);
            if up == probe {
                return Some(false);
            }
            probe = up;
        }
        if let Some(link) = dangling {
            // Follow this link ONE hop, keeping whatever path hung below it.
            let dest = read_link(&link).ok()?;
            let dir = dirname(&link);
            let mut parts: Vec<&str> = if is_absolute(&dest) {
                vec![&dest]
            } else {
                vec![&dir, &dest]
            };
            parts.extend(tail.iter().map(String::as_str));
            target = join(&parts);
            continue;
        }
        let existing = real_path(&probe)?;
        let mut parts = vec![existing.as_str()];
        parts.extend(tail.iter().map(String::as_str));
        let real = join(&parts);
        let inside = sb_js::path::relative(&root, &real, cwd);
        if inside.is_empty() {
            return Some(true);
        }
        if is_absolute(&inside) {
            return Some(false);
        }
        // By SEGMENT: "..design" is a name, ".." is an escape.
        return Some(
            !inside
                .split(std::path::MAIN_SEPARATOR)
                .any(|segment| segment == ".."),
        );
    }
    // Out of hops: a loop, or a chain nobody should be writing through.
    Some(false)
}

/// The identity of a document: sha256 of its exact bytes, as UTF-8.
pub(crate) fn sha256_of(text: &JsString) -> String {
    Sha256::digest(text.to_string_lossy().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What a design named in chat is read from: text as it is, the rest through the document
/// extractor.
pub(crate) const NAMED_TEXT_EXTENSIONS: [&str; 3] = [".md", ".markdown", ".txt"];
pub(crate) const NAMED_DESIGN_EXTENSIONS: [&str; 8] = [
    ".md",
    ".markdown",
    ".txt",
    ".docx",
    ".odt",
    ".rtf",
    ".pdf",
    ".pptx",
];

pub(crate) fn read_gdd_file(project_root: &str, gdd_path: &str) -> Option<JsString> {
    read_gdd_bytes(project_root, gdd_path)
        .map(|bytes| JsString::from(String::from_utf8_lossy(&bytes).into_owned()))
}

pub(crate) fn read_gdd_bytes(project_root: &str, gdd_path: &str) -> Option<Vec<u8>> {
    // The read side is held inside the project exactly as the write side is.
    if !path_is_inside_project(project_root, gdd_path) {
        return None;
    }
    std::fs::read(join(&[project_root, gdd_path])).ok()
}

/// `mkdirSync(dirname(path), { recursive: true }); writeFileSync(path, text, "utf8")`, with the
/// message Node gives what it throws.
pub(crate) fn write_new_file(path: &str, text: &JsString) -> Result<(), String> {
    let dir = dirname(path);
    let failed = |error: &std::io::Error, call: &str, at: &str| {
        format!("{}, {call} '{at}'", sb_log::node_fs::reason(error))
    };
    sb_log::node_fs::make_dirs(std::path::Path::new(&dir))
        .map_err(|e| failed(&e, "mkdir", &dir))?;
    std::fs::write(path, text.to_string_lossy()).map_err(|e| failed(&e, "open", path))
}

/// What `locateNamedGdd` answers for the name a chat message gave.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Located {
    Path(String),
    Outside,
    Link,
    Missing,
    Several(Vec<String>),
}

/// The project-relative path of a GDD a chat message named.
pub(crate) fn locate_named_gdd(
    env: &Env,
    project_root: &str,
    named: &str,
) -> Result<Located, JsError> {
    if URL.test(&units(named))? {
        return Ok(Located::Link);
    }
    let spelled = if HOME_PREFIX.test(&units(named))? {
        // `os.homedir()` reads `USERPROFILE` on Windows.
        let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = env.get(key).cloned();
        let home = home.unwrap_or_else(sb_log::runtime_paths::home_dir);
        join(&[&home, named.get(2..).unwrap_or_default()])
    } else {
        named.to_owned()
    };
    // A drive-letter path names no place on this machine unless it is Windows.
    if DRIVE_PREFIX.test(&units(&spelled))? && !cfg!(windows) {
        return Ok(Located::Outside);
    }
    let Some(rel) = project_relative_target(project_root, &spelled) else {
        return Ok(Located::Outside);
    };
    let mut places = vec![rel.clone()];
    if !is_absolute(&spelled) {
        places.push(format!("docs/{rel}"));
    }
    let is_file =
        |path: &str| std::fs::metadata(join(&[project_root, path])).is_ok_and(|m| m.is_file());
    let inside = |path: String| {
        if path_is_inside_project(project_root, &path) {
            Located::Path(path)
        } else {
            Located::Outside
        }
    };
    if let Some(exact) = places.iter().find(|p| is_file(p)) {
        return Ok(inside(exact.clone()));
    }
    if NAMED_DESIGN_EXTENSIONS.contains(&sb_js::to_lower_case(extname(&rel)).as_str()) {
        return Ok(Located::Missing);
    }
    let mut found: Vec<String> = places
        .iter()
        .flat_map(|place| {
            NAMED_DESIGN_EXTENSIONS
                .iter()
                .map(move |ext| format!("{place}{ext}"))
        })
        .filter(|p| is_file(p))
        .collect();
    Ok(match found.len() {
        0 => Located::Missing,
        1 => inside(found.remove(0)),
        _ => Located::Several(found),
    })
}

/// The document a gate on a named document holds, as the chat names it.
pub(crate) fn held_document_name(gdd_path: Option<&str>) -> JsString {
    JsString::from(match gdd_path {
        Some(path) => format!("`{path}`"),
        None => "the document you named".to_owned(),
    })
}

/// How much of a GDD that is not in the project one sprint prompt carries.
const TEXT_ONLY_GDD_QUOTE_CHARS: usize = 24_000;

/// What a sprint prompt quotes of a GDD no agent can open: the whole text when it fits,
/// otherwise its passages about `topic`, in document order. A cut always says it is one.
pub(crate) fn quote_gdd_for(
    gdd_text: &JsString,
    topic: &JsString,
    budget: Option<usize>,
) -> Result<JsString, JsError> {
    let budget = budget.unwrap_or(TEXT_ONLY_GDD_QUOTE_CHARS);
    let text = gdd_text.units();
    if text.len() <= budget {
        return Ok(gdd_text.clone());
    }
    let gap = units("\n\n");
    let mut blocks: Vec<Vec<u16>> = Vec::new();
    for block in BLANK_LINES.split(text)? {
        match blocks.last_mut() {
            Some(previous) if HEADING_ONLY.test(previous)? => {
                previous.extend_from_slice(&gap);
                previous.extend_from_slice(&block);
            }
            _ => blocks.push(block),
        }
    }
    let topic = topic.to_string_lossy();
    let mut picked: Vec<Vec<u16>> = Vec::new();
    let mut used = 0;
    for block in blocks {
        if used + block.len() > budget
            || !quote_is_about(&topic, &String::from_utf16_lossy(&block))?
        {
            continue;
        }
        used += block.len() + 2;
        picked.push(block);
    }
    let cut = if picked.is_empty() {
        format!("only its first {budget} are quoted")
    } else {
        "only its passages about this item are quoted".to_owned()
    };
    let mut out = if picked.is_empty() {
        sl(text, 0, budget).to_vec()
    } else {
        picked.join(gap.as_slice())
    };
    out.extend(units(&format!(
        "\n\n[… the GDD runs {} characters; {cut} …]",
        text.len()
    )));
    Ok(js(out))
}

/// The path that holds `gdd_text` once it is written there, or `None` when it cannot be.
/// THE APPROVED DOCUMENT IS THE ONE ON DISK.
pub(crate) fn keep_gdd_text(
    project_root: &str,
    gdd_text: &JsString,
    gdd_path: &str,
) -> Option<String> {
    if read_gdd_file(project_root, gdd_path).as_ref() == Some(gdd_text) {
        return Some(gdd_path.to_owned());
    }
    // …INSIDE THE PROJECT ONLY.
    if !path_is_inside_project(project_root, gdd_path) {
        super::manager::warn(
            "The GDD path leaves the project; the intake text stands alone",
            [("gddPath", gdd_path.into())],
        );
        return None;
    }
    let full = join(&[project_root, gdd_path]);
    match write_new_file(&full, gdd_text) {
        Ok(()) => Some(gdd_path.to_owned()),
        Err(error) => {
            super::manager::warn(
                "The approved GDD could not be written to its path; the intake text stands alone",
                [("gddPath", gdd_path.into()), ("error", error.into())],
            );
            // …AND WITHOUT THE PATH: the file there does not hold this text.
            None
        }
    }
}
