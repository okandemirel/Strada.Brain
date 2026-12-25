//! Worlds as `fixtures/sb-unity/W7-UNI1/record.ts` builds them: a project in a temporary folder.

#![allow(dead_code, clippy::unwrap_used)]

use std::path::Path;

use sb_js::cmp16;

pub mod core;
pub mod memory;

/// `name/`, `name ->` with its target, or a file's text, for every entry outside `Packages/`.
pub fn tree(root: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    walk(Path::new(root), "", &mut out);
    out
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, Option<String>)>) {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| cmp16(a, b));
    for name in names {
        if prefix.is_empty() && name == "Packages" {
            continue;
        }
        let full = dir.join(&name);
        let rel = format!("{prefix}{name}");
        let kind = std::fs::symlink_metadata(&full).unwrap().file_type();
        if kind.is_symlink() {
            let to = std::fs::read_link(&full).unwrap();
            out.push((format!("{rel} ->"), Some(to.to_string_lossy().into_owned())));
        } else if kind.is_dir() {
            out.push((format!("{rel}/"), None));
            walk(&full, &format!("{rel}/"), out);
        } else {
            let body = std::fs::read(&full).unwrap();
            out.push((rel, Some(String::from_utf8_lossy(&body).into_owned())));
        }
    }
}

pub fn put(root: &str, rel: &str, text: &str) {
    let target = Path::new(root).join(rel);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(target, text).unwrap();
}

pub fn link(root: &str, at: &str, to: &str) {
    let target = Path::new(root).join(at);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(to, target).unwrap();
}
