//! `src/security/user-authorized-paths.ts`: the files a person named in their own message,
//! which may therefore be read. Read-only, exact paths only.

use hashlink::LinkedHashMap;
use sb_js::jsre::{self, RegExp};
use sb_js::uri::file_url_to_path;
use sb_js::{JsError, len16, path};
use sb_log::runtime_paths::home_dir;

use crate::re::{fixed, test, units};

// A quoted span that starts like a path is one path, spaces and all.
fixed!(
    QUOTED_PATH,
    r#"(["'`])((?:\/|~\/|[A-Za-z]:[\\/]|file:\/\/)(?:(?!\1)[^\n])*)\1"#,
    "gu"
);
// POSIX `/…` and `~/…`, Windows `C:\…` and `file://`; a POSIX path may carry shell escapes.
fixed!(
    PATH,
    r#"(?:^|[\s"'`(<])((?:\/|~\/)(?:\\[^\n]|[^\s"'`)<>|\\])+|[A-Za-z]:[\\/][^\s"'`)<>|]+|file:\/\/[^\s"'`)<>|]+)"#,
    "gu"
);
// Trailing punctuation belongs to the sentence; an escaped character is the path's own.
fixed!(PUNCTUATION, r"(?<!\\)[.,;:!?)\]}]+$", "u");
fixed!(FILE_URL, r"^file:\/\/", "iu");
fixed!(ESCAPE, r"\\(.)", "gu");

pub(crate) fn current_dir() -> String {
    std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn replace(text: &str, re: &RegExp, with: &str) -> Result<String, JsError> {
    let out = jsre::try_replace(&units(text), &mut re.clone(), &units(with))?;
    Ok(String::from_utf16_lossy(&out))
}

/// A path as the user wrote it, as an absolute path: `~/` is their home.
pub fn resolve_user_named_path(named: &str) -> String {
    match named.strip_prefix("~/") {
        Some(rest) => path::join(&[&home_dir(), rest]),
        None => path::resolve(&[named], current_dir),
    }
}

/// What one matched candidate names, or nothing when it names no file.
fn named_path_of(candidate: &str, quoted: bool) -> Result<Option<String>, JsError> {
    let candidate = if quoted {
        sb_js::trim_end(candidate)
    } else {
        candidate
    };
    let mut text = replace(candidate, &PUNCTUATION, "")?;
    if test(&FILE_URL, &text)? {
        let Some(found) = file_url_to_path(&text, cfg!(windows)) else {
            return Ok(None);
        };
        text = found;
    } else if !quoted && (text.starts_with('/') || text.starts_with("~/")) {
        text = replace(&text, &ESCAPE, "$1")?;
    }
    // A bare "/" is not a file the user asked for.
    Ok((len16(&text) >= 2).then(|| resolve_user_named_path(&text)))
}

fn add(found: &mut Vec<String>, named: Option<String>) {
    if let Some(named) = named
        && !found.contains(&named)
    {
        found.push(named);
    }
}

/// Every absolute path the user wrote, resolved and de-duplicated.
pub fn extract_user_authorized_paths(message: &str) -> Result<Vec<String>, JsError> {
    let mut found = Vec::new();
    if message.is_empty() {
        return Ok(found);
    }
    // Quoted spans first, then blanked: their words are not paths of their own.
    let input = units(message);
    let mut failed = None;
    let unquoted = jsre::try_replace_fn(&input, &mut QUOTED_PATH.clone(), &mut |m, s| {
        let candidate = String::from_utf16_lossy(m.group(s, 2).unwrap_or_default());
        match named_path_of(&candidate, true) {
            Ok(named) => add(&mut found, named),
            Err(e) => failed = Some(e),
        }
        units(" ")
    })?;
    if let Some(e) = failed {
        return Err(e);
    }
    let mut re = PATH.clone();
    while let Some(m) = re.try_exec(&unquoted)? {
        let candidate = String::from_utf16_lossy(m.group(&unquoted, 1).unwrap_or_default());
        add(&mut found, named_path_of(&candidate, false)?);
    }
    Ok(found)
}

/// How many chats' authorizations one store keeps; the least recently written go first.
pub const MAX_AUTHORIZED_CHATS: usize = 256;

/// How many paths one chat keeps; the oldest go first.
pub const MAX_AUTHORIZED_PATHS_PER_CHAT: usize = 64;

/// The process-wide store, in order of last writing.
pub type AuthorizedStore = LinkedHashMap<String, Vec<String>>;

pub fn remember_user_authorized_paths(store: &mut AuthorizedStore, key: &str, paths: &[String]) {
    if paths.is_empty() {
        return;
    }
    let old = store.remove(key).unwrap_or_default();
    let mut merged: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in old.iter().chain(paths) {
        if seen.insert(path.as_str()) {
            merged.push(path.clone());
        }
    }
    let from = merged.len().saturating_sub(MAX_AUTHORIZED_PATHS_PER_CHAT);
    store.insert(key.to_owned(), merged.split_off(from));
    while store.len() > MAX_AUTHORIZED_CHATS {
        store.pop_front();
    }
}

/// May this exact file be read on the user's authority? Equality of resolved paths only.
pub fn is_user_authorized_path(target: &str, authorized: Option<&[String]>) -> bool {
    let Some(authorized) = authorized.filter(|a| !a.is_empty()) else {
        return false;
    };
    let resolved = resolve_user_named_path(target);
    authorized.contains(&resolved)
}
