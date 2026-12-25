//! Where a sprite goes.

use sb_js::{JsString, path};
use sb_verify::agents::autonomy::built_as_specified::is_placeholder_grade_png;

use crate::assets_local::machine;
use crate::fsx;

fn slashed(text: &[u16]) -> Vec<u16> {
    text.iter()
        .map(|&u| {
            if u == u16::from(b'\\') {
                u16::from(b'/')
            } else {
                u
            }
        })
        .collect()
}

fn is_slash(u: &u16) -> bool {
    *u == u16::from(b'/')
}

/// `/\.png$/i`.
fn ends_with_png(text: &[u16]) -> bool {
    let Some(tail) = text.len().checked_sub(4).map(|at| &text[at..]) else {
        return false;
    };
    tail.iter()
        .zip(b".png")
        .all(|(&u, &want)| u8::try_from(u).is_ok_and(|u| u.to_ascii_lowercase() == want))
}

/// `/^assets(\/|$)/i`, and with `back` also a backslash.
pub(crate) fn starts_under_assets(dir: &[u16], back: bool) -> bool {
    let word = dir.len() >= 6
        && dir[..6]
            .iter()
            .zip(b"assets")
            .all(|(&u, &want)| u8::try_from(u).is_ok_and(|u| u.to_ascii_lowercase() == want));
    word && dir
        .get(6)
        .is_none_or(|u| is_slash(u) || (back && *u == u16::from(b'\\')))
}

/// Where a sprite goes, from what the model wrote: a name carrying directories, or a whole
/// `Assets/` path, or a trailing `.png`, means what it obviously means. Returns the name and
/// the folder.
#[must_use]
pub fn split_sprite_target(raw_name: &JsString, dir_rel: &JsString) -> (JsString, JsString) {
    let trimmed = sb_js::trim_units(raw_name.units());
    let mut name = slashed(trimmed);
    if ends_with_png(&name) {
        name.truncate(name.len() - 4);
    }
    let mut dir = slashed(dir_rel.units());
    while dir.last().is_some_and(is_slash) {
        dir.pop();
    }
    if let Some(slash) = name.iter().rposition(is_slash) {
        let mut head = &name[..slash];
        while head.first().is_some_and(is_slash) {
            head = &head[1..];
        }
        while head.last().is_some_and(is_slash) {
            head = &head[..head.len() - 1];
        }
        // "." and ".." are not folders a sprite is drawn into: leave the name whole so the
        // name rule refuses it.
        let dot = u16::from(b'.');
        if head
            .split(is_slash)
            .any(|segment| segment == [dot] || segment == [dot, dot])
        {
            return (
                JsString::from_units(trimmed.to_vec()),
                JsString::from_units(dir),
            );
        }
        if !head.is_empty() {
            dir = if starts_under_assets(head, false) {
                head.to_vec()
            } else {
                let mut joined = dir;
                joined.push(u16::from(b'/'));
                joined.extend_from_slice(head);
                joined
            };
        }
        name = name[slash + 1..].to_vec();
    }
    (JsString::from_units(name), JsString::from_units(dir))
}

const WALK_SKIP: [&str; 9] = [
    ".git",
    "Library",
    "Temp",
    "Logs",
    "obj",
    "node_modules",
    ".strada",
    ".strada-memory",
    "Packages",
];

fn walk_pngs(dir: &str, out: &mut Vec<String>, depth: u32) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = fsx::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let full = path::join(&[dir, &entry.name]);
        if entry.kind == sb_js::dir::Kind::Directory {
            if !WALK_SKIP.contains(&entry.name.as_str()) {
                walk_pngs(&full, out, depth + 1);
            }
        } else if ends_with_png(&entry.name.encode_utf16().collect::<Vec<_>>()) {
            out.push(full);
        }
    }
}

/// Is this PNG, by its file name, the sprite `name`? Paths may be native Windows ones.
#[must_use]
pub fn is_png_named(file_path: &str, name: &str) -> bool {
    let file = file_path.rsplit(['/', '\\']).next().unwrap_or_default();
    file.strip_suffix(".png") == Some(name)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SameStemPlaceholder {
    None,
    One { dir_rel: String, rel_file: String },
    Many { matches: Vec<String> },
}

/// A bare name that names an existing placeholder elsewhere under `Assets/` means that
/// placeholder; several matches are for the caller to refuse.
#[must_use]
pub fn find_same_stem_placeholder(
    project_path: &str,
    name: &str,
    dir_rel: &JsString,
) -> SameStemPlaceholder {
    let dir = String::from_utf16_lossy(&slashed(dir_rel.units()));
    let intended = path::join(&[project_path, &dir, &format!("{name}.png")]);
    if fsx::exists(&intended) {
        return SameStemPlaceholder::None;
    }
    let mut all = Vec::new();
    walk_pngs(&path::join(&[project_path, "Assets"]), &mut all, 0);
    let rels: Vec<String> = all
        .iter()
        .filter(|abs| is_png_named(abs, name) && is_placeholder_grade_png(abs))
        .map(|abs| path::relative(project_path, abs, machine::cwd).replace('\\', "/"))
        .collect();
    match rels.as_slice() {
        [] => SameStemPlaceholder::None,
        [rel_file] => SameStemPlaceholder::One {
            // `slice(0, lastIndexOf("/"))`, which drops a character when there is none.
            dir_rel: match rel_file.rfind('/') {
                Some(at) => rel_file.get(..at).unwrap_or_default().to_owned(),
                None => {
                    let mut all_but_last = rel_file.clone();
                    all_but_last.pop();
                    all_but_last
                }
            },
            rel_file: rel_file.clone(),
        },
        _ => SameStemPlaceholder::Many { matches: rels },
    }
}
