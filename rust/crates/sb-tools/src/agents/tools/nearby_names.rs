//! `agents/tools/nearby-names.ts`: what to say beside a miss.

use std::collections::{HashSet, VecDeque};
use std::future::ready;

use sb_js::{path, to_lower_case};

use super::fsx;
use super::js;

/// What is actually in the directory the caller aimed at.
pub async fn nearby_names(full_path: &str) -> String {
    // No directory, or unreadable: the plain miss is the whole answer.
    let Ok(entries) = ready(fsx::read_dir(&path::dirname(full_path))).await else {
        return String::new();
    };
    let wanted: Vec<u16> = to_lower_case(path::basename(full_path))
        .encode_utf16()
        .collect();
    // Anything sharing a leading run of characters is a likelier candidate than
    // whatever the directory happens to list first.
    let mut scored: Vec<(usize, String)> = entries
        .into_iter()
        .map(|entry| {
            (
                shared_prefix(&to_lower_case(&entry.name), &wanted),
                entry.name,
            )
        })
        .collect();
    scored.sort_by_key(|(shared, _)| std::cmp::Reverse(*shared));
    let names: Vec<String> = scored.into_iter().take(5).map(|(_, name)| name).collect();
    if names.is_empty() {
        return String::new();
    }
    format!(" — that directory holds: {}", names.join(", "))
}

fn shared_prefix(name: &str, wanted: &[u16]) -> usize {
    name.encode_utf16()
        .zip(wanted)
        .take_while(|(a, b)| a == *b)
        .count()
}

/// Directories that hold build output or dependencies, not the project's own source.
const SKIP_DIRECTORIES: [&str; 13] = [
    "Library",
    "Temp",
    "Obj",
    "obj",
    "Build",
    "Builds",
    "Logs",
    "node_modules",
    ".git",
    ".strada-memory",
    "bin",
    "dist",
    "UserSettings",
];

/// A bound, so a miss inside a large project stays a cheap answer.
const MAX_DIRECTORIES_SCANNED: usize = 2000;

/// The same filename, somewhere else in the project.
pub async fn same_name_elsewhere(project_root: &str, full_path: &str, limit: usize) -> Vec<String> {
    let skipped: HashSet<&str> = SKIP_DIRECTORIES.into_iter().collect();
    let wanted = path::basename(full_path);
    let mut found = Vec::new();
    let mut queue = VecDeque::from([project_root.to_owned()]);
    let mut scanned = 0;

    while found.len() < limit && scanned < MAX_DIRECTORIES_SCANNED {
        let Some(dir) = queue.pop_front() else { break };
        scanned += 1;
        // Unreadable directory: not the caller's problem to hear about.
        let Ok(entries) = ready(fsx::read_dir(&dir)).await else {
            continue;
        };
        for entry in entries {
            let child = path::join(&[&dir, &entry.name]);
            if entry.kind == sb_js::dir::Kind::Directory {
                if !skipped.contains(entry.name.as_str()) {
                    queue.push_back(child);
                }
            } else if entry.name == wanted && child != full_path {
                found.push(js::relative(project_root, &child));
                if found.len() >= limit {
                    break;
                }
            }
        }
    }
    found
}
