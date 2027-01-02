//! The zone of the process, as Node finds it on Unix (ICU's `detectHostTimeZone`).
//!
//! The zone's ID is `TZ` when that has the shape of an ID (an empty one included), else what
//! `/etc/localtime` links to. When ICU has no zone of that ID, or the ID is three or four
//! letters and its offset is not the C library's, the zone is a fixed one at the C library's
//! standard offset. That offset is read here as the C library reads `TZ`: a time zone file, else a
//! POSIX zone string, else UTC.

use std::path::Path;
use std::sync::{OnceLock, PoisonError, RwLock};

use super::tz::Zone;
use super::zone_ids::RESOLVED;

const ZONEINFO: &str = "/usr/share/zoneinfo";

/// A process's zone and its ID as `Intl.DateTimeFormat().resolvedOptions().timeZone` gives it,
/// `None` where that is `undefined`.
pub struct SystemZone {
    pub id: Option<String>,
    pub zone: Zone,
}

/// The `TZ` that was given last, and its zone.
static GIVEN: RwLock<Option<(Option<String>, &'static SystemZone)>> = RwLock::new(None);

/// The `TZ` of `process.env` when a `.env` was loaded: from here on it is the process's zone, as
/// setting `process.env.TZ` makes it in Node. `None` is a `TZ` that was deleted.
pub fn set_process_tz(tz: Option<&str>) {
    let mut given = GIVEN.write().unwrap_or_else(PoisonError::into_inner);
    if given
        .as_ref()
        .is_none_or(|(before, _)| before.as_deref() != tz)
    {
        // Kept for good, as the zones handed out are: a program loads a `.env` a few times.
        let zone = Box::leak(Box::new(host_zone(tz)));
        *given = Some((tz.map(str::to_owned), zone));
    }
}

/// The process's zone: the one given last, else the one it was started with, read once.
pub fn system_zone() -> (Option<&'static str>, &'static Zone) {
    static OWN: OnceLock<SystemZone> = OnceLock::new();
    let given = GIVEN.read().unwrap_or_else(PoisonError::into_inner);
    let system = match &*given {
        Some((_, zone)) => zone,
        None => OWN.get_or_init(|| host_zone(std::env::var("TZ").ok().as_deref())),
    };
    (system.id.as_deref(), &system.zone)
}

/// The zone this machine gives a process whose `TZ` is `tz`.
pub fn host_zone(tz: Option<&str>) -> SystemZone {
    detect_zone(tz, Path::new("/etc/localtime"), Path::new(ZONEINFO))
}

/// The zone of a process whose `TZ` is `tz`, with the link and the zone folder of its machine.
pub fn detect_zone(tz: Option<&str>, localtime: &Path, zoneinfo: &Path) -> SystemZone {
    let id = tz
        .filter(|tz| is_zone_id(tz))
        .map(|tz| without_prefix(tz.strip_prefix(':').unwrap_or(tz)).to_owned())
        .or_else(|| from_link(localtime))
        .unwrap_or_else(|| "UTC".to_owned());
    let c_offset = c_offset_ms(tz, localtime, zoneinfo);
    let short = (3..=4).contains(&id.chars().count());
    let zone = Zone::named(id.as_bytes())
        .filter(|zone| !short || zone.raw_offset_ms(now_ms()) == c_offset)
        .unwrap_or_else(|| Zone::fixed(c_offset));
    SystemZone {
        id: resolved(&id),
        zone,
    }
}

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// What `resolvedOptions().timeZone` says for the host ID.
fn resolved(id: &str) -> Option<String> {
    if id.is_empty() {
        return Some("Etc/Unknown".to_owned());
    }
    if Zone::named(id.as_bytes()).is_some() {
        return match RESOLVED.binary_search_by(|(name, _)| (*name).cmp(id)) {
            Ok(at) => RESOLVED
                .get(at)
                .and_then(|(_, to)| to.map(ToOwned::to_owned)),
            Err(_) => Some(id.to_owned()),
        };
    }
    custom_gmt(id)
}

/// ICU's custom IDs `GMT+h` and `GMT+hh`, written `+hh:00`.
fn custom_gmt(id: &str) -> Option<String> {
    let rest = id
        .get(..3)
        .filter(|head| head.eq_ignore_ascii_case("gmt"))
        .and_then(|_| id.get(3..))?;
    let sign = rest.chars().next().filter(|c| matches!(c, '+' | '-'))?;
    let digits = rest.get(1..)?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let hours: u32 = digits.parse().ok().filter(|h| *h <= 23)?;
    match hours {
        // Node 26 names a zero offset with an empty string.
        0 => Some(String::new()),
        _ => Some(format!("{sign}{hours:02}:00")),
    }
}

/// The C library's `-timezone` after `tzset` with this `TZ`, in milliseconds east of UTC.
fn c_offset_ms(tz: Option<&str>, localtime: &Path, zoneinfo: &Path) -> i32 {
    let Some(tz) = tz else {
        return file_offset_ms(localtime).unwrap_or(0);
    };
    if tz.is_empty() {
        return 0;
    }
    let (file_only, name) = match tz.strip_prefix(':') {
        Some(name) => (true, name),
        None => (false, tz),
    };
    // `join` keeps an absolute name as it is.
    if let Some(offset) = file_offset_ms(&zoneinfo.join(name)) {
        return offset;
    }
    if file_only {
        return 0;
    }
    posix_offset_ms(name).unwrap_or(0)
}

/// The standard offset of a time zone file: that of the POSIX string it ends with.
fn file_offset_ms(path: &Path) -> Option<i32> {
    // A zone file is a few kilobytes; `TZ` must not make this read something else.
    const LARGEST: u64 = 1 << 20;
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > LARGEST {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if !bytes.starts_with(b"TZif") {
        return None;
    }
    let footer = bytes.strip_suffix(b"\n")?.rsplit(|b| *b == b'\n').next()?;
    posix_offset_ms(std::str::from_utf8(footer).ok()?)
}

/// The standard offset of `STDoffset[DST[offset][,rule]]`, `None` where the string is not one.
fn posix_offset_ms(text: &str) -> Option<i32> {
    let rest = match text.strip_prefix('<') {
        Some(quoted) => quoted.split_once('>')?.1,
        None => text.trim_start_matches(|c: char| !c.is_ascii_digit() && !",-+".contains(c)),
    };
    // POSIX counts west of Greenwich.
    let (sign, mut rest) = match rest.strip_prefix('-') {
        Some(rest) => (1, rest),
        None => (-1, rest.strip_prefix('+').unwrap_or(rest)),
    };
    let mut seconds = 0;
    for (scale, limit) in [(3600, 167), (60, 59), (1, 60)] {
        let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        let digits = rest.strip_suffix(after)?;
        let value: i32 = digits.parse().ok().filter(|v| *v <= limit)?;
        seconds += value * scale;
        match after.strip_prefix(':') {
            Some(next) if scale > 1 => rest = next,
            _ => {
                rest = after;
                break;
            }
        }
    }
    // A daylight saving part must at least begin with a name.
    if rest.starts_with(|c: char| c.is_ascii_digit() || ",-+:".contains(c)) {
        return None;
    }
    Some(sign * seconds * 1000)
}

fn from_link(link: &Path) -> Option<String> {
    const TAIL: &str = "/zoneinfo/";
    let id_in = |path: std::path::PathBuf| {
        let text = path.into_os_string().into_string().ok()?;
        let (_, id) = text.split_once(TAIL)?;
        let id = without_prefix(id);
        (id != "posixrules" && is_zone_id(id)).then(|| id.to_owned())
    };
    // The link's own text first: it keeps the name the machine was set to.
    std::fs::read_link(link)
        .ok()
        .and_then(id_in)
        .or_else(|| std::fs::canonicalize(link).ok().and_then(id_in))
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
