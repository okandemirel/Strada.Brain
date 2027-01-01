//! `agents/tools/unity/meta-file-utils.ts`: GUIDs and `.meta` files of a Unity project.

use std::fs;
use std::io;
use std::path::Path;

use sb_js::jsre::RegExp;
use sb_js::number::{number_to_string, to_number};
use sb_js::{JsError, path, to_lower_case};
use sb_log::node_fs;

use crate::read::MAX_STRING_LENGTH;

#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    /// What `writeFileSync` threw.
    #[error("{0}")]
    Write(String),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
}

/// A Unity GUID: a random UUID's 32 lowercase hex characters.
pub fn generate_unity_guid() -> String {
    let mut bytes = [0_u8; 16];
    // Without a random source Node does not start.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The importers the generation tools write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetImporter {
    TextureImporter,
    ModelImporter,
    AudioImporter,
}

impl AssetImporter {
    pub fn name(self) -> &'static str {
        match self {
            Self::TextureImporter => "TextureImporter",
            Self::ModelImporter => "ModelImporter",
            Self::AudioImporter => "AudioImporter",
        }
    }
}

/// The regenerated image's dimensions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageSize {
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ImporterMetaOptions {
    /// A kept sprite sheet whose slices no longer fit inside it is re-templated.
    pub image: Option<ImageSize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImporterMetaResult {
    pub guid: String,
    /// The existing meta was kept (possibly with textureType/spriteMode corrected).
    pub kept: bool,
    /// Why an existing meta of the right importer was re-templated anyway.
    pub reason: Option<String>,
}

struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// `readFileSync(file, "utf8")`, nothing where it throws. It refuses a file by its bytes, where
/// the promise's `readFile` counts the text.
fn read_text(file: &str) -> Option<Vec<u16>> {
    let limit = MAX_STRING_LENGTH as u64;
    if fs::metadata(file).ok()?.len() >= limit {
        return None;
    }
    let bytes = fs::read(file).ok()?;
    Some(String::from_utf8_lossy(&bytes).encode_utf16().collect())
}

/// `writeFileSync(file, text, "utf8")`.
fn write_text(file: &str, text: &[u16]) -> Result<(), MetaError> {
    if file.contains('\0') {
        return Err(MetaError::Write(node_fs::null_byte_path("path", file)));
    }
    let bytes = String::from_utf16_lossy(text);
    let failed =
        |e: io::Error, at: String| MetaError::Write(format!("{}, {at}", node_fs::reason(&e)));
    let mut open = fs::File::create(file).map_err(|e| {
        // Windows refuses a folder here with an access error; Node's `open` calls it `EISDIR`.
        let e = if cfg!(windows)
            && e.kind() == io::ErrorKind::PermissionDenied
            && fs::metadata(file).is_ok_and(|m| m.is_dir())
        {
            node_fs::node_error("EISDIR")
        } else {
            e
        };
        failed(e, format!("open '{file}'"))
    })?;
    io::Write::write_all(&mut open, bytes.as_bytes()).map_err(|e| failed(e, "write".to_owned()))
}

/// Every slice rect in a `TextureImporter` meta's spriteSheet.
fn sprite_slice_rects(meta: &[u16]) -> Result<Vec<Rect>, JsError> {
    let mut re = RegExp::from_str(
        r"^[ \t]+rect:[ \t]*\{x:[ \t]*(-?[\d.]+),[ \t]*y:[ \t]*(-?[\d.]+),[ \t]*width:[ \t]*([\d.]+),[ \t]*height:[ \t]*([\d.]+)\}",
        "gm",
    )?;
    let mut rects = Vec::new();
    while let Some(m) = re.try_exec(meta)? {
        let number = |i| {
            to_number(&String::from_utf16_lossy(
                m.group(meta, i).unwrap_or_default(),
            ))
        };
        rects.push(Rect {
            x: number(1),
            y: number(2),
            width: number(3),
            height: number(4),
        });
    }
    Ok(rects)
}

/// Replaces the first match of a two- or three-part line with its prefix and what `value` makes
/// of the second group.
fn set_line(
    text: &[u16],
    line: &mut RegExp,
    value: impl Fn(&[u16]) -> Vec<u16>,
) -> Result<Vec<u16>, JsError> {
    let Some(m) = line.try_exec(text)? else {
        return Ok(text.to_vec());
    };
    let mut out = text.get(..m.index).unwrap_or_default().to_vec();
    out.extend_from_slice(m.group(text, 1).unwrap_or_default());
    out.extend(value(m.group(text, 2).unwrap_or_default()));
    out.extend_from_slice(text.get(m.end..).unwrap_or_default());
    Ok(out)
}

/// Writes a generated asset's `.meta` without discarding what a person authored: a meta of the
/// right importer is kept, anything else is replaced by the template with the existing GUID.
///
/// # Errors
///
/// What `writeFileSync` threw.
pub fn write_importer_meta(
    meta_file_path: &str,
    importer: AssetImporter,
    template: &dyn Fn(&str) -> String,
    options: ImporterMetaOptions,
) -> Result<ImporterMetaResult, MetaError> {
    let existing = read_text(meta_file_path);
    let guid_match = match &existing {
        Some(text) => RegExp::from_str(r"guid:\s*([0-9a-f]{32})", "i")?
            .try_exec(text)?
            .and_then(|m| m.group(text, 1).map(String::from_utf16_lossy)),
        None => None,
    };
    let found = guid_match.is_some();
    let guid = guid_match.map_or_else(generate_unity_guid, |g| to_lower_case(&g));
    let same_importer = match &existing {
        Some(text) => {
            RegExp::from_str(&format!(r"^{}:\s*$", importer.name()), "m")?.try_test(text)?
        }
        None => false,
    };
    let from_template = |reason: Option<String>| -> Result<ImporterMetaResult, MetaError> {
        let text: Vec<u16> = template(&guid).encode_utf16().collect();
        write_text(meta_file_path, &text)?;
        Ok(ImporterMetaResult {
            guid: guid.clone(),
            kept: false,
            reason,
        })
    };
    let Some(existing) = existing.filter(|_| found && same_importer) else {
        return from_template(None);
    };
    if importer == AssetImporter::TextureImporter {
        // Only what makes the file a usable sprite: textureType 8, and a sprite mode that is not
        // "none". A meta without those lines gets the template.
        let mut type_line = RegExp::from_str(r"^([ \t]+textureType:[ \t]*)(\d+)[ \t]*$", "m")?;
        let mut mode_line = RegExp::from_str(r"^([ \t]+spriteMode:[ \t]*)(\d+)[ \t]*$", "m")?;
        if !type_line.try_test(&existing)? || !mode_line.try_test(&existing)? {
            return from_template(Some(
                "the existing TextureImporter meta has no textureType/spriteMode line".to_owned(),
            ));
        }
        let slices = sprite_slice_rects(&existing)?;
        if let Some(ImageSize { width, height }) = options.image {
            let outside = slices
                .iter()
                .filter(|r| {
                    r.x < 0.0 || r.y < 0.0 || r.x + r.width > width || r.y + r.height > height
                })
                .count();
            if outside > 0 {
                return from_template(Some(format!(
                    "{outside} of {} sprite-sheet slices no longer fit the regenerated {}×{} image",
                    slices.len(),
                    number_to_string(width),
                    number_to_string(height)
                )));
            }
        }
        let enforced = set_line(&existing, &mut type_line, |_| vec![u16::from(b'8')])?;
        let sliced = if slices.is_empty() { b'1' } else { b'2' };
        let enforced = set_line(&enforced, &mut mode_line, |mode| {
            if mode == [u16::from(b'0')] {
                vec![u16::from(sliced)]
            } else {
                mode.to_vec()
            }
        })?;
        if enforced != existing {
            write_text(meta_file_path, &enforced)?;
        }
    }
    Ok(ImporterMetaResult {
        guid,
        kept: true,
        reason: None,
    })
}

/// The `.meta` path of a file or directory.
pub fn meta_path_for(file_path: &str) -> String {
    format!("{file_path}.meta")
}

/// Directories inside a Unity project that are skipped during asset scanning.
pub const UNITY_EXCLUDED_DIRS: [&str; 5] = ["Library", "Temp", "Logs", "obj", "Builds"];

fn real_path(of: &str) -> Option<String> {
    sb_log::node_fs::canonicalize(Path::new(of))
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

pub(crate) fn cwd() -> String {
    std::env::current_dir().map_or_else(|_| "/".to_owned(), |d| d.to_string_lossy().into_owned())
}

/// The roots a project path can appear under: as given, and resolved through symlinks.
fn project_roots(project_path: &str) -> Vec<String> {
    let lexical = path::normalize(project_path);
    match real_path(project_path).map(|r| path::normalize(&r)) {
        Some(real) if real != lexical => vec![lexical, real],
        _ => vec![lexical],
    }
}

/// The real form of a path that may not exist yet: its nearest existing ancestor resolved, the
/// rest appended.
fn real_file_form(file_path: &str) -> String {
    let mut existing = file_path.to_owned();
    let mut rest: Vec<String> = Vec::new();
    loop {
        if let Some(mut real) = real_path(&existing) {
            for name in rest.iter().rev() {
                real.push(path::SEP);
                real.push_str(name);
            }
            return path::normalize(&real);
        }
        let parent = path::dirname(&existing);
        if parent == existing {
            return file_path.to_owned();
        }
        rest.push(path::basename(&existing).to_owned());
        existing = parent;
    }
}

/// Whether a path is inside `Assets/` and should have a `.meta` file. `file_path` may be the
/// lexical or the real form of the path; both roots are tried.
pub fn should_generate_meta(file_path: &str, project_path: &str) -> bool {
    let normalized = path::normalize(file_path);
    if normalized.ends_with(".meta") {
        return false;
    }
    let roots = project_roots(project_path);
    let real = real_file_form(&normalized);
    let files = [Some(&normalized), (real != normalized).then_some(&real)];
    for root in &roots {
        for file in files.iter().flatten() {
            let relative = path::relative(root, file, cwd);
            if relative.is_empty() || relative.starts_with("..") || path::is_absolute(&relative) {
                continue;
            }
            let mut segments = relative.split(path::SEP);
            return segments.next() == Some("Assets")
                && !segments.any(|s| UNITY_EXCLUDED_DIRS.contains(&s));
        }
    }
    false
}

/// The `.meta` content of a regular file, its importer chosen by the extension.
pub fn generate_meta_content(guid: &str, file_extension: &str) -> String {
    let lower = to_lower_case(file_extension);
    let ext = lower.strip_prefix('.').unwrap_or(&lower);
    let body = match ext {
        "cs" => [
            "MonoImporter:",
            "  externalObjects: {}",
            "  serializedVersion: 2",
            "  defaultReferences: []",
            "  executionOrder: 0",
            "  icon: {instanceID: 0}",
        ]
        .as_slice(),
        "shader" | "cginc" | "hlsl" => [
            "ShaderImporter:",
            "  externalObjects: {}",
            "  defaultTextures: []",
            "  nonModifiableTextures: []",
            "  preprocessorOverride: 0",
        ]
        .as_slice(),
        _ => ["DefaultImporter:", "  externalObjects: {}"].as_slice(),
    };
    meta(guid, body)
}

/// The `.meta` content of a folder.
pub fn generate_folder_meta_content(guid: &str) -> String {
    meta(
        guid,
        &[
            "folderAsset: yes",
            "DefaultImporter:",
            "  externalObjects: {}",
        ],
    )
}

fn meta(guid: &str, body: &[&str]) -> String {
    format!(
        "fileFormatVersion: 2\nguid: {guid}\n{}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n",
        body.join("\n")
    )
}
