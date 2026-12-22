//! The zone of the process, as ICU finds it on Unix: `TZ` if it is a zone ID, else what
//! `/etc/localtime` links to, else UTC. ICU's last resort, matching the C library's zone names,
//! is left out: it needs foreign calls and only runs when both of these fail.

use std::path::Path;
use std::sync::OnceLock;

use super::tz::Zone;

/// The process's zone and its ID (`Intl.DateTimeFormat().resolvedOptions().timeZone`), read once:
/// the app never changes `TZ`.
pub fn system_zone() -> (&'static str, &'static Zone) {
    static SYSTEM: OnceLock<(String, Zone)> = OnceLock::new();
    let (id, zone) = SYSTEM.get_or_init(|| {
        let id = std::env::var("TZ")
            .ok()
            .and_then(|tz| from_env(&tz))
            .or_else(|| from_link(Path::new("/etc/localtime")));
        id.and_then(|id| Zone::named(id.as_bytes()).map(|zone| (id, zone)))
            .unwrap_or_else(|| ("UTC".to_owned(), Zone::utc()))
    });
    (id, zone)
}

fn from_env(tz: &str) -> Option<String> {
    if !is_zone_id(tz) || tz.is_empty() {
        return None;
    }
    Some(without_prefix(tz.strip_prefix(':').unwrap_or(tz)).to_owned())
}

fn from_link(link: &Path) -> Option<String> {
    const TAIL: &str = "/zoneinfo/";
    let id_in = |path: std::path::PathBuf| {
        let text = path.into_os_string().into_string().ok()?;
        let (_, id) = text.split_once(TAIL)?;
        let id = without_prefix(id);
        (id != "posixrules" && is_zone_id(id)).then(|| id.to_owned())
    };
    std::fs::canonicalize(link)
        .ok()
        .and_then(id_in)
        // macOS links through a folder not named `zoneinfo`: the link's own text has it.
        .or_else(|| std::fs::read_link(link).ok().and_then(id_in))
}

/// `isValidOlsonID`: no comma and no digits but at most two at the end, or one of four POSIX
/// zones.
fn is_zone_id(id: &str) -> bool {
    let rest = id.trim_start_matches(|c: char| !c.is_ascii_digit() && c != ',');
    let digits = rest
        .chars()
        .take_while(char::is_ascii_digit)
        .take(2)
        .count();
    rest.chars().count() == digits || matches!(id, "PST8PDT" | "MST7MDT" | "CST6CDT" | "EST5EDT")
}

fn without_prefix(id: &str) -> &str {
    id.strip_prefix("posix/")
        .or_else(|| id.strip_prefix("right/"))
        .unwrap_or(id)
}
