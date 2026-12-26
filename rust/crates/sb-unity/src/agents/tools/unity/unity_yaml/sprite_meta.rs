//! The named sprites a texture's `.meta` records, and its importer mode.

use sb_contracts::AppError;
use sb_js::JsString;

use super::document::{read_units, write_atomic, yaml_scalar};
use super::{Said, group, replace, said, test, units};

/// The `fileID` Unity gives the single Sprite of a Single-mode texture.
pub const SINGLE_SPRITE_FILE_ID: &str = "21300000";

/// The sprite reference a `SpriteRenderer` holds.
#[must_use]
pub fn sprite_ref(guid: &str, file_id: &str) -> String {
    format!("{{fileID: {file_id}, guid: {guid}, type: 3}}")
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpriteTableEntry {
    /// The Sprite sub-asset's local `fileID`, what `m_Sprite` must carry.
    pub file_id: String,
    pub name: JsString,
}

/// `/^(\s*)/.exec(line)[1].length`.
fn indent(line: &[u16]) -> Result<usize, AppError> {
    Ok(group(r"^(\s*)", "", line, 1)?.map_or(0, |space| space.len()))
}

pub fn sprite_name_table(meta_text: &[u16]) -> Result<Vec<SpriteTableEntry>, AppError> {
    let lines: Vec<&[u16]> = meta_text.split(|&u| u == u16::from(b'\n')).collect();
    let mut start = None;
    for (i, line) in lines.iter().enumerate() {
        if test(r"^\s*internalIDToNameTable:", "", line)? {
            start = Some(i);
            break;
        }
    }
    let Some(start) = start else {
        return Ok(Vec::new());
    };
    let key_line = lines.get(start).copied().unwrap_or_default();
    if test(r"internalIDToNameTable:\s*\[\s*\]\s*\r?$", "", key_line)? {
        return Ok(Vec::new());
    }
    let key_indent = indent(key_line)?;
    let mut out = Vec::new();
    let mut pending: Option<String> = None;
    for line in lines.iter().skip(start + 1) {
        let line = line.strip_suffix(&[u16::from(b'\r')]).unwrap_or(line);
        if sb_js::trim_units(line).is_empty() {
            continue;
        }
        let depth = indent(line)?;
        let is_item = test(r"^\s*-\s", "", line)? || test(r"^\s*-$", "", line)?;
        // A sibling key at the table's own indent (or shallower) ends the table.
        if !is_item && depth <= key_indent {
            break;
        }
        if is_item {
            pending = None;
        }
        if let Some(id) = group(r"(?:^|\{|\s)213:\s*(-?\d+)", "", line, 1)? {
            pending = Some(String::from_utf16_lossy(&id));
        }
        if let Some(name) = group(r"^\s*second:\s*(.*)$", "", line, 1)?
            && let Some(file_id) = pending.take()
        {
            out.push(SpriteTableEntry {
                file_id,
                name: yaml_scalar(sb_js::trim_units(&name)),
            });
        }
    }
    Ok(out)
}

/// `names.join(", ")`.
fn listed(table: &[SpriteTableEntry]) -> JsString {
    let names: Vec<&[u16]> = table.iter().map(|e| e.name.units()).collect();
    JsString::from_units(names.join(&[u16::from(b','), u16::from(b' ')][..]))
}

/// The `fileID` `m_Sprite` must carry for `sprite_name` in this texture, read from the
/// `.meta` on every call.
pub fn resolve_sprite_file_id(
    meta_path: &str,
    sprite_name: Option<&JsString>,
) -> Result<String, Said> {
    let table = sprite_name_table(&read_units(meta_path)?)?;
    let names = listed(&table);
    let Some(wanted) = sprite_name else {
        if table.len() > 1 {
            let head = format!(
                "{meta_path} is a sprite SHEET with {} sprites — name one with spriteName (have: ",
                table.len()
            );
            return Err(said(&[
                &units(&head),
                names.units(),
                &units("); binding without a name would point at the wrong sprite"),
            ]));
        }
        return Ok(table
            .first()
            .map_or_else(|| SINGLE_SPRITE_FILE_ID.to_owned(), |e| e.file_id.clone()));
    };
    if let Some(hit) = table.iter().find(|e| e.name == *wanted) {
        return Ok(hit.file_id.clone());
    }
    let head = units("no sprite named \"");
    if table.is_empty() {
        let tail = format!(
            "\": {meta_path} records no named sprites (its internalIDToNameTable is empty — \
             the texture is imported as a single sprite, so omit spriteName, or re-slice it as a sheet)"
        );
        return Err(said(&[&head, wanted.units(), &units(&tail)]));
    }
    Err(said(&[
        &head,
        wanted.units(),
        &units(&format!("\" in {meta_path} (have: ")),
        names.units(),
        &units(")"),
    ]))
}

/// Makes a texture's `.meta` import as a Sprite. Returns whether the meta was changed.
pub fn ensure_sprite_importer(meta_path: &str) -> Result<bool, AppError> {
    let text = read_units(meta_path)?;
    if test(r"^\s*textureType: 8\r?$", "m", &text)?
        && test(r"^\s*spriteMode: [12]\r?$", "m", &text)?
    {
        return Ok(false);
    }
    let mut next = replace(
        r"^(\s*)textureType: \d+(\r?)$",
        "m",
        &text,
        "$1textureType: 8$2",
    )?;
    // A sheet (spriteMode 2) keeps its slices; only a non-sprite mode becomes Single.
    if !test(r"^\s*spriteMode: 2\r?$", "m", &next)? {
        next = replace(
            r"^(\s*)spriteMode: \d+(\r?)$",
            "m",
            &next,
            "$1spriteMode: 1$2",
        )?;
    }
    if next == text {
        return Ok(false);
    }
    write_atomic(meta_path, &next)?;
    Ok(true)
}
