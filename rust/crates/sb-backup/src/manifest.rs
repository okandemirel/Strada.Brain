//! `databases.manifest.json`: what was copied and where it came from. A restore reads it as
//! untrusted input and checks every field.

use sb_js::json::{self, Object, Value};
use sb_js::path;

use crate::Error;
use crate::fs_safety::{self, exists};
use crate::inventory::LinkEntry;

pub const BACKUP_MANIFEST_FILE: &str = "databases.manifest.json";

/// A copied database or blob. A blob has a digest; only a database has links.
#[derive(Clone, Debug)]
pub struct Entry {
    pub root: String,
    pub relative: String,
    pub source: String,
    pub backup: String,
    /// A JavaScript number: a byte count.
    pub bytes: f64,
    pub sha256: Option<String>,
    pub links: Option<Vec<LinkEntry>>,
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub created_at_iso: String,
    pub timestamp: Option<String>,
    /// Root label and the directory it was read from, in the order of the object.
    pub roots: Vec<(String, String)>,
    pub databases: Vec<Entry>,
    pub blobs: Option<Vec<Entry>>,
    /// Rows whose bytes the backup does not hold. Nothing reads it back.
    pub missing_blobs: Option<Vec<Value>>,
}

impl Manifest {
    pub fn root(&self, name: &str) -> Option<&str> {
        let found = self.roots.iter().find(|(n, _)| n == name);
        found.map(|(_, dir)| dir.as_str())
    }
}

pub fn backup_manifest_path(backup_dir: &str) -> String {
    path::join(&[backup_dir, BACKUP_MANIFEST_FILE])
}

fn object<const N: usize>(properties: [(&str, Value); N]) -> Object {
    let mut out = Object::new();
    for (name, value) in properties {
        out.insert(name, value);
    }
    out
}

fn entry_value(entry: &Entry) -> Value {
    let mut out = object([
        ("root", Value::from(entry.root.as_str())),
        ("relative", Value::from(entry.relative.as_str())),
        ("source", Value::from(entry.source.as_str())),
        ("backup", Value::from(entry.backup.as_str())),
        ("bytes", Value::Number(entry.bytes)),
    ]);
    if let Some(sha256) = &entry.sha256 {
        out.insert("sha256", sha256.as_str());
    }
    if let Some(links) = &entry.links {
        let links: Vec<Value> = links
            .iter()
            .map(|link| {
                Value::Object(object([
                    ("root", Value::from(link.root.as_str())),
                    ("relative", Value::from(link.relative.as_str())),
                    ("source", Value::from(link.source.as_str())),
                ]))
            })
            .collect();
        out.insert("links", links);
    }
    Value::Object(out)
}

/// The file a backup writes: `JSON.stringify(manifest, null, 2)` and a newline.
pub(crate) fn write_manifest(backup_dir: &str, manifest: &Manifest) -> Result<(), Error> {
    let entries = |list: &[Entry]| list.iter().map(entry_value).collect::<Vec<_>>();
    let mut out = object([
        ("version", Value::Number(1.0)),
        (
            "createdAtIso",
            Value::from(manifest.created_at_iso.as_str()),
        ),
    ]);
    if let Some(timestamp) = &manifest.timestamp {
        out.insert("timestamp", timestamp.as_str());
    }
    let mut roots = Object::new();
    for (name, dir) in &manifest.roots {
        roots.insert(name.as_str(), dir.as_str());
    }
    out.insert("roots", Value::Object(roots));
    out.insert("databases", entries(&manifest.databases));
    if let Some(blobs) = &manifest.blobs {
        out.insert("blobs", entries(blobs));
    }
    if let Some(missing) = &manifest.missing_blobs {
        out.insert("missingBlobs", missing.clone());
    }
    let text =
        json::stringify_pretty(&Value::Object(out), "  ").map_err(|e| Error::Range(e.message))?;
    fs_safety::write(&backup_manifest_path(backup_dir), &format!("{text}\n"))
}

fn string(value: Option<&Value>, field: &str, at: &str) -> Result<String, Error> {
    match value {
        Some(Value::String(s)) if !s.is_empty() => Ok(s.to_string_lossy()),
        other => {
            let shown = match other {
                None => "undefined".to_owned(),
                Some(value) => json::stringify(value).map_err(|e| Error::Range(e.message))?,
            };
            Err(Error::Error(format!(
                "{at}: {field} is not a string ({shown})"
            )))
        }
    }
}

fn byte_count(value: Option<&Value>, at: &str) -> Result<f64, Error> {
    match value {
        Some(Value::Number(n)) if n.is_finite() && n.fract() == 0.0 && *n >= 0.0 => Ok(*n),
        other => {
            let shown = match other {
                None => "undefined".to_owned(),
                Some(value) => json::stringify(value).map_err(|e| Error::Range(e.message))?,
            };
            Err(Error::Error(format!(
                "{at}: bytes is not a byte count ({shown})"
            )))
        }
    }
}

/// A relative path that stays inside `inside` by its spelling; the disk is asked later.
fn relative_path(
    value: Option<&Value>,
    field: &str,
    at: &str,
    inside: &str,
) -> Result<String, Error> {
    let raw = string(value, field, at)?;
    let drive = matches!(raw.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    if path::is_absolute(&raw) || drive {
        return Err(Error::Error(format!(
            "{at}: {field} is absolute ({raw}) — a manifest names paths inside {inside}"
        )));
    }
    let normalised = path::normalize(&raw);
    if normalised.split(['\\', '/']).any(|part| part == "..") {
        return Err(Error::Error(format!(
            "{at}: {field} ({raw}) climbs outside {inside}"
        )));
    }
    Ok(raw)
}

fn links(value: Option<&Value>, at: &str) -> Result<Option<Vec<LinkEntry>>, Error> {
    let list = match value {
        None => return Ok(None),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(Error::Error(format!("{at}: links is not a list"))),
    };
    let mut out = Vec::new();
    for (j, raw) in list.iter().enumerate() {
        let Value::Object(link) = raw else {
            return Err(Error::Error(format!("{at}: links[{j}] is not an object")));
        };
        out.push(LinkEntry {
            root: string(link.get("root"), &format!("links[{j}].root"), at)?,
            relative: relative_path(
                link.get("relative"),
                &format!("links[{j}].relative"),
                at,
                "the root it belongs to",
            )?,
            source: string(link.get("source"), &format!("links[{j}].source"), at)?,
        });
    }
    Ok(Some(out))
}

/// The fields in the order the original checks them, which decides the message.
fn entry(raw: &Value, at: &str, blob: bool) -> Result<Entry, Error> {
    let Value::Object(entry) = raw else {
        return Err(Error::Error(format!("{at}: not an object")));
    };
    let (mut sha256, mut linked) = (None, None);
    if blob {
        let digest = string(entry.get("sha256"), "sha256", at)?;
        let hex = |c: char| matches!(c, '0'..='9' | 'a'..='f');
        if sb_js::len16(&digest) != 64 || !digest.chars().all(hex) {
            return Err(Error::Error(format!(
                "{at}: sha256 is not a SHA-256 digest ({digest})"
            )));
        }
        sha256 = Some(digest);
    } else {
        linked = links(entry.get("links"), at)?;
    }
    Ok(Entry {
        root: string(entry.get("root"), "root", at)?,
        relative: relative_path(
            entry.get("relative"),
            "relative",
            at,
            "the root it belongs to",
        )?,
        source: string(entry.get("source"), "source", at)?,
        backup: relative_path(entry.get("backup"), "backup", at, "the backup directory")?,
        bytes: byte_count(entry.get("bytes"), at)?,
        sha256,
        links: linked,
    })
}

/// `readBackupManifest(backupDir)`.
pub fn read_backup_manifest(backup_dir: &str) -> Result<Manifest, Error> {
    let file = backup_manifest_path(backup_dir);
    if !exists(&file) {
        return Err(Error::Error(format!(
            "No {BACKUP_MANIFEST_FILE} in {backup_dir} — not a database backup"
        )));
    }
    let at = format!("{BACKUP_MANIFEST_FILE} in {backup_dir}");
    let parsed = fs_safety::read(&file)
        .map_err(|e| e.message().to_owned())
        .and_then(|bytes| json::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| e.message))
        .map_err(|why| Error::Error(format!("{at} is not JSON: {why}")))?;
    let unsupported = |why: &str| Error::Error(format!("Unsupported {at}{why}"));
    let Value::Object(manifest) = &parsed else {
        return Err(unsupported(": not an object"));
    };
    let version = manifest.get("version").and_then(Value::as_number);
    let Some(Value::Array(databases)) = manifest.get("databases") else {
        return Err(unsupported(""));
    };
    if version != Some(1.0) {
        return Err(unsupported(""));
    }
    let blobs = match manifest.get("blobs") {
        None => None,
        Some(Value::Array(blobs)) => Some(blobs),
        Some(_) => return Err(unsupported(": blobs is not a list")),
    };
    let Some(Value::Object(table)) = manifest.get("roots") else {
        return Err(unsupported(": roots is not a table"));
    };
    let mut roots = Vec::new();
    for (name, dir) in table.iter() {
        let name = name.to_string_lossy();
        let dir = string(Some(dir), &format!("roots[\"{name}\"]"), &at)?;
        roots.push((name, dir));
    }
    let list = |raw: &[Value], field: &str, blob: bool| -> Result<Vec<Entry>, Error> {
        raw.iter()
            .enumerate()
            .map(|(i, raw)| entry(raw, &format!("{at}, {field}[{i}]"), blob))
            .collect()
    };
    let text = |name: &str| match manifest.get(name) {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    };
    let databases = list(databases, "databases", false)?;
    let blobs = blobs.map(|b| list(b, "blobs", true)).transpose()?;
    Ok(Manifest {
        created_at_iso: text("createdAtIso").unwrap_or_default(),
        timestamp: text("timestamp"),
        roots,
        databases,
        blobs,
        missing_blobs: match manifest.get("missingBlobs") {
            Some(Value::Array(missing)) => Some(missing.clone()),
            _ => None,
        },
    })
}
