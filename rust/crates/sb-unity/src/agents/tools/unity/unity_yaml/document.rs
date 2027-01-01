//! A `.unity` or `.prefab` as its preamble and documents, text preserved, and the scalars in it.

use std::collections::HashSet;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_rt::common::rename::FsError;

use super::{group, test};
use crate::agents::tools::unity::tool_input::{fs_thrown, thrown};
use crate::fsx;

/// One `--- !u!` document.
#[derive(Clone, Debug, PartialEq)]
pub struct UnityDoc {
    /// 212 for `SpriteRenderer`, 1 for `GameObject`, 4 for Transform, 1001 for `PrefabInstance`.
    pub class_id: f64,
    pub file_id: String,
    pub stripped: bool,
    /// From the header line (inclusive) to the next header (exclusive).
    pub text: JsString,
}

/// What [`split_unity_docs`] found.
#[derive(Clone, Debug, PartialEq)]
pub struct UnityDocs {
    pub preamble: JsString,
    pub docs: Vec<UnityDoc>,
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `lines.join("\n")`.
fn lines_joined(lines: &[&[u16]]) -> Vec<u16> {
    lines.join(&u16::from(b'\n'))
}

pub fn split_unity_docs(text: &[u16]) -> Result<UnityDocs, AppError> {
    let mut header =
        RegExp::from_str(r"^--- !u!(\d+) &(-?\d+)( stripped)?\s*$", "").map_err(thrown)?;
    let mut docs = Vec::new();
    let mut preamble: Vec<&[u16]> = Vec::new();
    let mut current: Option<(f64, String, bool, Vec<&[u16]>)> = None;
    let done = |(class_id, file_id, stripped, lines): (f64, String, bool, Vec<&[u16]>),
                newline: bool| {
        let mut body = lines_joined(&lines);
        if newline {
            body.push(u16::from(b'\n'));
        }
        UnityDoc {
            class_id,
            file_id,
            stripped,
            text: JsString::from_units(body),
        }
    };
    for line in text.split(|&u| u == u16::from(b'\n')) {
        if let Some(found) = header.try_exec(line).map_err(thrown)? {
            let part = |i| String::from_utf16_lossy(found.group(line, i).unwrap_or_default());
            let next = (
                sb_js::number::to_number(&part(1)),
                part(2),
                found.get(3).is_some(),
                vec![line],
            );
            if let Some(previous) = current.replace(next) {
                docs.push(done(previous, true));
            }
        } else if let Some((.., lines)) = &mut current {
            lines.push(line);
        } else {
            preamble.push(line);
        }
    }
    // The last document keeps whatever trailing newline the file had.
    if let Some(last) = current {
        docs.push(done(last, false));
    }
    let mut head = lines_joined(&preamble);
    if !preamble.is_empty() {
        head.push(u16::from(b'\n'));
    }
    Ok(UnityDocs {
        preamble: JsString::from_units(head),
        docs,
    })
}

#[must_use]
pub fn join_unity_docs(preamble: &JsString, docs: &[UnityDoc]) -> JsString {
    let newline = u16::from(b'\n');
    let mut out = preamble.units().to_vec();
    for (i, doc) in docs.iter().enumerate() {
        out.extend_from_slice(doc.text.units());
        if i + 1 < docs.len() && doc.text.units().last() != Some(&newline) {
            out.push(newline);
        }
    }
    if out.last() != Some(&newline) {
        out.push(newline);
    }
    JsString::from_units(out)
}

/// `name: value` at a document's first indent.
pub(crate) fn field(doc: &UnityDoc, name: &str) -> Result<Option<JsString>, AppError> {
    let source = format!(r"^  {name}: (.*?)\r?$");
    Ok(group(&source, "m", doc.text.units(), 1)?.map(|raw| yaml_scalar(sb_js::trim_units(&raw))))
}

/// A plain or quoted scalar as Unity writes it, as its string value.
#[must_use]
pub fn yaml_scalar(raw: &[u16]) -> JsString {
    let quoted = |q: u8| {
        raw.len() >= 2 && raw.first() == Some(&u16::from(q)) && raw.last() == Some(&u16::from(q))
    };
    let inner = raw.get(1..raw.len().saturating_sub(1)).unwrap_or_default();
    let inner = JsString::from_units(inner.to_vec());
    let replace =
        |s: &[u16], from: &str, to: &str| sb_js::jsre::replace_all_str(s, &units(from), &units(to));
    if quoted(b'"') {
        let once = replace(inner.units(), "\\\"", "\"");
        return JsString::from_units(replace(&once, "\\\\", "\\"));
    }
    if quoted(b'\'') {
        return JsString::from_units(replace(inner.units(), "''", "'"));
    }
    JsString::from_units(raw.to_vec())
}

/// A string as a scalar Unity reads back unchanged, quoted when it needs to be.
pub fn yaml_string(value: &JsString) -> Result<JsString, AppError> {
    if test(r"^[A-Za-z0-9_][A-Za-z0-9_ .\-]*$", "", value.units())?
        && !test(r"\s$", "", value.units())?
    {
        return Ok(value.clone());
    }
    let mut out = units("\"");
    for &unit in value.units() {
        if unit == u16::from(b'\\') || unit == u16::from(b'"') {
            out.push(u16::from(b'\\'));
        }
        out.push(unit);
    }
    out.push(u16::from(b'"'));
    Ok(JsString::from_units(out))
}

pub(crate) fn ref_file_id(value: Option<&JsString>) -> Result<Option<String>, AppError> {
    let Some(value) = value else {
        return Ok(None);
    };
    Ok(group(r"fileID: (-?\d+)", "", value.units(), 1)?.map(|id| String::from_utf16_lossy(&id)))
}

/// A fresh, positive, 62-bit file id not already used in the file.
#[must_use]
pub fn fresh_file_id(taken: &HashSet<String>) -> String {
    loop {
        let mut bytes = [0_u8; 8];
        // Without a random source Node does not start.
        #[allow(clippy::expect_used)]
        getrandom::fill(&mut bytes).expect("the system gives no random bytes");
        let id = (u64::from_be_bytes(bytes) & ((1 << 62) - 1)).to_string();
        if id != "0" && !taken.contains(&id) {
            return id;
        }
    }
}

/// The guid a `.meta` carries; nothing for one that cannot be read.
#[must_use]
pub fn meta_guid(meta_path: &str) -> Option<String> {
    let text = units(&fsx::read_text(meta_path).ok()?);
    group(r"^guid: ([0-9a-f]{32})$", "m", &text, 1)
        .ok()
        .flatten()
        .map(|guid| String::from_utf16_lossy(&guid))
}

/// `readFileSync(path, "utf8")`, as JavaScript holds it.
pub(crate) fn read_units(path: &str) -> Result<Vec<u16>, AppError> {
    fsx::read_text(path)
        .map(|text| units(&text))
        .map_err(fs_thrown)
}

pub(crate) fn write_atomic(path: &str, text: &[u16]) -> Result<(), AppError> {
    let tmp = format!("{path}.strada-tmp");
    let bytes = String::from_utf16_lossy(text);
    fsx::write(&tmp, bytes.as_bytes()).map_err(fs_thrown)?;
    sb_log::node_fs::rename(&tmp, path)
        .map_err(|e| fs_thrown(FsError::new(&e, &format!("rename '{tmp}' -> '{path}'"))))
}
