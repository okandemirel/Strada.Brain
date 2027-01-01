//! `campaign/evidence-ledger.ts`: what a player artifact is made of — the manifest a build wrote
//! and the layout a Unity player leaves beside its executable.

use std::collections::HashSet;
use std::fs;
use std::io;

use sb_js::json::{self, Value};
use sb_js::{DepthGuard, JsString, cmp16, path, to_lower_case};

pub const ARTIFACT_MANIFEST_SUFFIX: &str = ".strada-artifact.json";
pub const ARTIFACT_MANIFEST_VERSION: &str = "strada-manifest-v1";

/// The manifest a build wrote for an artifact.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtifactManifest {
    pub bytes: String,
    pub files: Vec<JsString>,
}

/// `readdirSync(dir).sort()`: the names Node decodes, in UTF-16 order.
pub(crate) fn read_names(dir: &str) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort_by(|a, b| cmp16(a, b));
    Ok(names)
}

/// `statSync(path).isDirectory()`.
pub(crate) fn is_directory(at: &str) -> io::Result<bool> {
    Ok(fs::metadata(at)?.is_dir())
}

fn realpath(at: &str) -> io::Result<String> {
    Ok(sb_log::node_fs::canonicalize(at)?
        .to_string_lossy()
        .into_owned())
}

fn cwd() -> String {
    sb_log::runtime_paths::safe_current_working_directory("/")
}

/// The manifest a build wrote for this artifact, or nothing. A manifest that leaves the game out
/// is not adopted; a declared file the tree does not have leaves the artifact with no digest.
pub fn artifact_manifest(artifact: &str) -> Option<ArtifactManifest> {
    let bytes = fs::read(format!("{artifact}{ARTIFACT_MANIFEST_SUFFIX}")).ok()?;
    let bytes = String::from_utf8_lossy(&bytes).into_owned();
    let parsed = json::parse(&bytes).ok()?;
    let version = parsed.get("version")?.as_str()?;
    if !version
        .units()
        .iter()
        .copied()
        .eq(ARTIFACT_MANIFEST_VERSION.encode_utf16())
    {
        return None;
    }
    let listed = parsed.get("files")?.as_array()?;
    if listed.is_empty() {
        return None;
    }
    let mut files = Vec::new();
    for entry in listed {
        let Value::String(entry) = entry else {
            return None;
        };
        let units: Vec<u16> = entry.units().to_vec();
        if leaves_the_layout(&units) {
            return None;
        }
        files.push(normalize_entry(&units));
    }
    if !manifest_covers_the_game(artifact, &files).ok()? {
        return None;
    }
    Some(ArtifactManifest { bytes, files })
}

/// `entry === "" || entry.includes("..") || entry.startsWith("/") || /^[A-Za-z]:[\\/]/`.
fn leaves_the_layout(units: &[u16]) -> bool {
    let is = |u: u16, c: char| u32::from(u) == u32::from(c);
    if units.is_empty() || units.windows(2).any(|w| is(w[0], '.') && is(w[1], '.')) {
        return true;
    }
    if units.first().is_some_and(|u| is(*u, '/')) {
        return true;
    }
    matches!(units, [drive, colon, slash, ..]
        if u8::try_from(*drive).is_ok_and(|b| b.is_ascii_alphabetic())
            && is(*colon, ':')
            && (is(*slash, '\\') || is(*slash, '/')))
}

/// `entry.replace(/\\/g, "/").replace(/^\.\//, "")`.
fn normalize_entry(units: &[u16]) -> JsString {
    let slashed: Vec<u16> = units
        .iter()
        .map(|&u| {
            if u == u16::from(b'\\') {
                u16::from(b'/')
            } else {
                u
            }
        })
        .collect();
    let rest = slashed
        .strip_prefix(&[u16::from(b'.'), u16::from(b'/')])
        .unwrap_or(&slashed);
    JsString::from_units(rest.to_vec())
}

/// Does the manifest list every file of the game, as this process recognises its layout, and
/// nothing outside the folder it sits in? An error is what the original throws.
fn manifest_covers_the_game(artifact: &str, files: &[JsString]) -> io::Result<bool> {
    let base = path::dirname(artifact);
    let name = path::basename(artifact).to_owned();
    let Ok(directory) = is_directory(artifact) else {
        return Ok(false);
    };
    // Every entry is judged before containment is: a missing file adopts the manifest as it is.
    let layout_root = realpath(&base)?;
    let mut resolved = Vec::new();
    for rel in files {
        match realpath(&path::join(&[&base, &rel.to_string_lossy()])) {
            Ok(real) => resolved.push(real),
            Err(_) => return Ok(true),
        }
    }
    for real in &resolved {
        let inside = path::relative(&layout_root, real, cwd);
        if inside.is_empty() || inside.starts_with("..") || path::is_absolute(&inside) {
            return Ok(false);
        }
    }
    // By resolved identity, not by spelling.
    let listed: HashSet<String> = resolved.into_iter().collect();
    Ok(required_runtime_files(artifact, &base, &name, directory)?
        .iter()
        .all(|required| {
            realpath(&path::join(&[&base, required])).is_ok_and(|real| listed.contains(&real))
        }))
}

/// Deeper than a path the system takes can nest.
pub(crate) const WALK_DEPTH: usize = 4096;

fn walk_required(
    at: &str,
    rel: &str,
    required: &mut Vec<String>,
    depth: &mut DepthGuard,
) -> io::Result<()> {
    for entry in read_names(at)? {
        let child = path::join(&[at, &entry]);
        let child_rel = format!("{rel}/{entry}");
        if is_directory(&child)? {
            depth
                .enter(|depth| walk_required(&child, &child_rel, required, depth))
                .map_err(io::Error::other)??;
        } else {
            required.push(child_rel);
        }
    }
    Ok(())
}

/// The files a manifest has to list, relative to the folder it sits in, "/"-joined.
fn required_runtime_files(
    artifact: &str,
    base: &str,
    name: &str,
    directory: bool,
) -> io::Result<Vec<String>> {
    let mut required = Vec::new();
    if directory {
        walk_required(
            artifact,
            name,
            &mut required,
            &mut DepthGuard::new(WALK_DEPTH),
        )?;
        return Ok(required);
    }
    required.push(name.to_owned());
    for entry in read_names(base)? {
        let at = path::join(&[base, &entry]);
        let Ok(is_dir) = is_directory(&at) else {
            continue;
        };
        if is_dir {
            if is_data_dir(&entry) || is_runtime_dir(&entry) {
                walk_required(&at, &entry, &mut required, &mut DepthGuard::new(WALK_DEPTH))?;
            }
        } else if is_runtime_file(&entry) || is_companion_obb(&entry, name) {
            required.push(entry);
        }
    }
    Ok(required)
}

fn is_runtime_dir(entry: &str) -> bool {
    matches!(
        to_lower_case(entry).as_str(),
        "monobleedingedge" | "build" | "templatedata" | "plugins" | "streamingassets"
    )
}

fn is_runtime_file(entry: &str) -> bool {
    // A pattern whose stack runs out answers as no match; names are at most 255 bytes.
    re!(
        r"\.(?:dll|so|dylib)$|^GameAssembly\.|^UnityCrashHandler.*\.exe$",
        "i"
    )
    .test(entry)
    .unwrap_or(false)
}

/// This artifact's expansion files, and no other's.
pub(crate) fn is_companion_obb(entry: &str, artifact_name: &str) -> bool {
    // `replace(/\.[^.]+$/u, "")`: a last dot with something after it.
    let stem = match artifact_name.rsplit_once('.') {
        Some((stem, extension)) if !extension.is_empty() => stem,
        _ => artifact_name,
    };
    let stem = to_lower_case(stem);
    let lower = to_lower_case(entry);
    lower == format!("{stem}.main.obb") || lower == format!("{stem}.patch.obb")
}

fn is_data_dir(entry: &str) -> bool {
    re!(r"_data$", "i").test(entry).unwrap_or(false)
}

/// The directory a Unity player's parts live in, or the path itself.
pub fn player_layout_root(artifact: &str) -> String {
    layout_root(artifact).unwrap_or_else(|_| artifact.to_owned())
}

fn layout_root(artifact: &str) -> io::Result<String> {
    if is_directory(artifact)? {
        return Ok(artifact.to_owned());
    }
    let dir = path::dirname(artifact);
    let entries = read_names(&dir)?;
    let mut has_data = false;
    for entry in &entries {
        if is_data_dir(entry) && is_directory(&path::join(&[&dir, entry]))? {
            has_data = true;
            break;
        }
    }
    // A WebGL player is index.html beside its Build folder.
    let build_dir = entries.iter().find(|entry| to_lower_case(entry) == "build");
    let webgl = match build_dir {
        Some(build) if to_lower_case(path::basename(artifact)) == "index.html" => {
            is_directory(&path::join(&[&dir, build]))?
        }
        _ => false,
    };
    Ok(if has_data || webgl {
        dir
    } else {
        artifact.to_owned()
    })
}
