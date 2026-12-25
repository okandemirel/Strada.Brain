//! `generated-file.ts`: a generated stub is written only where nothing is there yet.

use std::future::ready;

use sb_js::{JsString, path};
use sb_rt::start;
use sb_security::Error;
use sb_security::agents::tools::file_write::write_file_inside_root;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Created,
    /// Something was there, and was left as it was.
    Kept,
}

/// Writes `content` at `full_path`, made with its folders, unless the path is taken.
///
/// # Errors
///
/// What making the folders or the contained write throws.
pub async fn create_generated_file(
    project_path: String,
    full_path: String,
    content: String,
) -> Result<Outcome, Error> {
    let folder = path::dirname(&full_path);
    ready(std::fs::create_dir_all(&folder)).await.map_err(|e| {
        let at = format!("mkdir '{folder}'");
        Error::Fs(sb_rt::common::rename::FsError::new(&e, &at))
    })?;
    let written =
        start(
            async move { write_file_inside_root(&project_path, &full_path, &content, true).await },
        )
        .await;
    match written {
        Ok(()) => Ok(Outcome::Created),
        Err(e) if e.code() == Some("EEXIST") => Ok(Outcome::Kept),
        Err(e) => Err(e),
    }
}

/// The refusal a single-file generator gives for a path that is not a `.cs` file.
#[must_use]
pub fn not_cs_file(kind: &str, rel_path: &JsString, class_name: &JsString) -> Option<JsString> {
    // `/\.cs$/i`: nothing but `c`, `C`, `s` and `S` folds to these letters.
    let units = rel_path.units();
    let tail = units.len().checked_sub(3).and_then(|at| units.get(at..));
    let is_cs = tail.is_some_and(|tail| {
        matches!(tail, [dot, c, s] if *dot == u16::from(b'.')
            && (*c | 0x20) == u16::from(b'c')
            && (*s | 0x20) == u16::from(b's'))
    });
    if is_cs {
        return None;
    }
    let mut out = JsString::from(
        format!("Error: path must name the .cs file the {kind} goes in (e.g., '…/").as_str(),
    );
    out.push(class_name);
    out.push_str(".cs'); '");
    out.push(rel_path);
    out.push_str(&format!(
        "' is not one, and Unity compiles only .cs files. No {kind} was generated."
    ));
    Some(out)
}

/// The refusal a single-file generator gives for a path that is already taken.
#[must_use]
pub fn already_exists(kind: &str, rel_path: &JsString) -> JsString {
    let mut out = JsString::from("Error: ");
    out.push(rel_path);
    out.push_str(&format!(
        " already exists, so no {kind} was generated and the file was left as it was. Read it \
         and edit it to change it; delete it first only if replacing it with a fresh stub is \
         really what you want."
    ));
    out
}
