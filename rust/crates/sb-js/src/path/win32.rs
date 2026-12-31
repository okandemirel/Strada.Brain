//! `path.win32` of Node's `lib/path.js`: names are compared without case and both separators
//! are taken.

fn is_separator(c: u16) -> bool {
    c == u16::from(b'/') || c == u16::from(b'\\')
}

fn is_letter(c: u16) -> bool {
    u8::try_from(c).is_ok_and(|c| c.is_ascii_alphabetic())
}

const BACKSLASH: u16 = b'\\' as u16;
const COLON: u16 = b':' as u16;

/// `path.win32.isAbsolute(p)`.
pub fn is_absolute(p: &str) -> bool {
    let mut units = p.encode_utf16();
    let Some(first) = units.next() else {
        return false;
    };
    is_separator(first)
        || (is_letter(first)
            && units.next() == Some(COLON)
            && units.next().is_some_and(is_separator))
}

/// What a path starts with: its device, where its names begin and whether it is absolute. All
/// positions are UTF-16 units.
fn root(path: &[u16]) -> (Vec<u16>, usize, bool) {
    let at = |i: usize| path.get(i).copied().unwrap_or(0);
    let len = path.len();
    let none = Vec::new();
    if len == 1 {
        let separator = is_separator(at(0));
        return (none, usize::from(separator), separator);
    }
    if is_separator(at(0)) {
        if !is_separator(at(1)) {
            return (none, 1, true);
        }
        // A UNC root: `\\first\second`.
        let skip = |mut j: usize, separators: bool| {
            while j < len && is_separator(at(j)) == separators {
                j += 1;
            }
            j
        };
        let first_end = skip(2, false);
        if first_end < len && first_end != 2 {
            let first = path.get(2..first_end).unwrap_or_default();
            let second = skip(first_end, true);
            if second < len && second != first_end {
                let end = skip(second, false);
                let mut device = vec![BACKSLASH, BACKSLASH];
                device.extend_from_slice(first);
                if first == [u16::from(b'.')] || first == [u16::from(b'?')] {
                    return (device, 4, true);
                }
                device.push(BACKSLASH);
                device.extend_from_slice(path.get(second..end).unwrap_or_default());
                return (device, end, true);
            }
        }
        return (none, 0, true);
    }
    if is_letter(at(0)) && at(1) == COLON {
        let device = path.get(..2).unwrap_or_default().to_vec();
        if len > 2 && is_separator(at(2)) {
            return (device, 3, true);
        }
        return (device, 2, false);
    }
    (none, 0, false)
}

fn at(s: &[u16], i: usize) -> u16 {
    s.get(i).copied().unwrap_or(0)
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn lower(units: &[u16]) -> Vec<u16> {
    crate::to_lower_case(&text(units)).encode_utf16().collect()
}

/// `path.win32.resolve(...parts)` for a process standing in `cwd()`. Windows' own current
/// folder of another drive (`=D:`) is read from the environment.
pub fn resolve(parts: &[&str], cwd: impl Fn() -> String) -> String {
    let mut device: Vec<u16> = Vec::new();
    let mut tail: Vec<u16> = Vec::new();
    let mut absolute = false;
    // The parts from the last to the first, then the current folder.
    for part in parts.iter().rev().map(Some).chain([None]) {
        let path: Vec<u16> = match part {
            Some(&"") => continue,
            Some(part) => part.encode_utf16().collect(),
            None if device.is_empty() => {
                let here = cwd();
                let nothing = parts.is_empty() || matches!(parts, [""] | ["."]);
                if nothing && here.starts_with(['/', '\\']) {
                    return if cfg!(windows) {
                        here
                    } else {
                        here.replace('/', "\\")
                    };
                }
                here.encode_utf16().collect()
            }
            None => drive_folder(&device, &cwd),
        };
        let (own_device, root_end, is_absolute) = root(&path);
        if !own_device.is_empty() {
            if device.is_empty() {
                device = own_device;
            } else if lower(&own_device) != lower(&device) {
                // Another device: this part does not apply.
                continue;
            }
        }
        if absolute {
            if !device.is_empty() {
                break;
            }
        } else {
            let mut joined = path.get(root_end..).unwrap_or_default().to_vec();
            joined.push(BACKSLASH);
            joined.extend(tail);
            tail = joined;
            absolute = is_absolute;
            if is_absolute && !device.is_empty() {
                break;
            }
        }
    }
    let tail = fold(&text(&tail), !absolute);
    let device = text(&device);
    if absolute {
        format!("{device}\\{tail}")
    } else {
        let whole = format!("{device}{tail}");
        if whole.is_empty() {
            ".".to_owned()
        } else {
            whole
        }
    }
}

/// The current folder of a drive, or its root when the process stands on another one.
fn drive_folder(device: &[u16], cwd: impl Fn() -> String) -> Vec<u16> {
    let own = std::env::var(format!("={}", text(device))).ok();
    let here: Vec<u16> = own
        .filter(|path| !path.is_empty())
        .unwrap_or_else(cwd)
        .encode_utf16()
        .collect();
    let elsewhere =
        lower(here.get(..2).unwrap_or(&here)) != lower(device) && here.get(2) == Some(&BACKSLASH);
    if elsewhere {
        let mut drive = device.to_vec();
        drive.push(BACKSLASH);
        drive
    } else {
        here
    }
}

/// The names of a tail: `.` and empty ones dropped, `..` folded into the one before.
fn fold(p: &str, above_root: bool) -> String {
    let mut out: Vec<&str> = Vec::new();
    for name in p.split(['/', '\\']) {
        match name {
            "" | "." => {}
            ".." if out.last().is_some_and(|last| *last != "..") => {
                out.pop();
            }
            ".." if above_root => out.push(".."),
            ".." => {}
            name => out.push(name),
        }
    }
    out.join("\\")
}

/// `path.win32.relative(from, to)`.
pub fn relative(from: &str, to: &str, cwd: impl Fn() -> String) -> String {
    if from == to {
        return String::new();
    }
    let (from_whole, to_whole) = (resolve(&[from], &cwd), resolve(&[to], &cwd));
    if from_whole == to_whole {
        return String::new();
    }
    let units = |p: &str| -> Vec<u16> { p.encode_utf16().collect() };
    let (from_orig, to_orig) = (units(&from_whole), units(&to_whole));
    let (from, to) = (lower(&from_orig), lower(&to_orig));
    if from == to {
        return String::new();
    }
    if from_orig.len() != from.len() || to_orig.len() != to.len() {
        return relative_by_names(&from_whole, &to_whole);
    }
    // Leading backslashes, and trailing ones (UNC paths only), are not compared.
    let trim = |p: &[u16]| {
        let start = p.iter().take_while(|c| **c == BACKSLASH).count();
        let mut end = p.len();
        while end > start + 1 && p.get(end - 1) == Some(&BACKSLASH) {
            end -= 1;
        }
        (start, end)
    };
    let (from_start, from_end) = trim(&from);
    let (to_start, to_end) = trim(&to);
    let (from_len, to_len) = (from_end - from_start, to_end - to_start);
    let length = from_len.min(to_len);
    let mut common: Option<usize> = None;
    let mut i = 0;
    while i < length {
        let c = from.get(from_start + i);
        if c != to.get(to_start + i) {
            break;
        }
        if c == Some(&BACKSLASH) {
            common = Some(i);
        }
        i += 1;
    }
    let rest = |start: usize, end: usize| text(to_orig.get(start..end).unwrap_or_default());
    // As a slice without an end: what follows `start`.
    let after = |start: usize| rest(start.min(to_orig.len()), to_orig.len());
    if i != length {
        if common.is_none() {
            return to_whole;
        }
    } else {
        if to_len > length {
            if to.get(to_start + i) == Some(&BACKSLASH) {
                return after(to_start + i + 1);
            }
            if i == 2 {
                return after(to_start + i);
            }
        }
        if from_len > length {
            if from.get(from_start + i) == Some(&BACKSLASH) {
                common = Some(i);
            } else if i == 2 {
                common = Some(3);
            }
        }
        common = common.or(Some(0));
    }
    let common = common.unwrap_or(0);
    let mut out = String::new();
    for at in from_start + common + 1..=from_end {
        if at == from_end || from.get(at) == Some(&BACKSLASH) {
            out.push_str(if out.is_empty() { ".." } else { "\\.." });
        }
    }
    let mut start = to_start + common;
    if !out.is_empty() {
        out.push_str(&rest(start.min(to_end), to_end));
        return out;
    }
    if to_orig.get(start) == Some(&BACKSLASH) {
        start += 1;
    }
    rest(start.min(to_end), to_end)
}

/// The way `relative` goes when lowering the case changed a length.
fn relative_by_names(from: &str, to: &str) -> String {
    let split = |p: &str| {
        let mut names: Vec<String> = p.split('\\').map(str::to_owned).collect();
        if names.last().is_some_and(String::is_empty) {
            names.pop();
        }
        names
    };
    let (from_names, to_names) = (split(from), split(to));
    let length = from_names.len().min(to_names.len());
    let i = from_names
        .iter()
        .zip(&to_names)
        .take_while(|(a, b)| crate::to_lower_case(a) == crate::to_lower_case(b))
        .count();
    let tail = || to_names.get(i..).unwrap_or_default().join("\\");
    let up = |n: usize| "..\\".repeat(n);
    if i == 0 {
        to.to_owned()
    } else if i == length {
        if to_names.len() > length {
            tail()
        } else if from_names.len() > length {
            format!("{}..", up(from_names.len() - 1 - i))
        } else {
            String::new()
        }
    } else {
        format!("{}{}", up(from_names.len() - i), tail())
    }
}

/// `WINDOWS_RESERVED_NAMES.includes(path.slice(0, colon).toUpperCase())`; with no colon the
/// original's `-1` drops the last unit.
fn is_reserved_name(path: &[u16], colon: Option<usize>) -> bool {
    let end = colon.unwrap_or(path.len().saturating_sub(1));
    let name = text(path.get(..end).unwrap_or_default()).to_uppercase();
    matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || name
            .strip_prefix("COM")
            .or_else(|| name.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

/// `path.win32.normalize(p)`.
pub fn normalize(p: &str) -> String {
    let path: Vec<u16> = p.encode_utf16().collect();
    let len = path.len();
    if len == 0 {
        return ".".to_owned();
    }
    if len == 1 {
        return if p == "/" {
            "\\".to_owned()
        } else {
            p.to_owned()
        };
    }
    let colon_from = |from: usize| {
        path.iter()
            .skip(from)
            .position(|&c| c == COLON)
            .map(|at| at + from)
    };
    let (mut device, mut root_end, absolute) = root(&path);
    let colon = colon_from(0);
    if device == [BACKSLASH, BACKSLASH, u16::from(b'.')]
        || device == [BACKSLASH, BACKSLASH, u16::from(b'?')]
    {
        // `\\?\COM1:` and the like name a device of their own.
        let end = colon.map_or(0, |at| at + 1);
        let possible = path.get(4..end).unwrap_or_default();
        if is_reserved_name(possible, possible.len().checked_sub(1)) {
            device = "\\\\?\\"
                .encode_utf16()
                .chain(possible.iter().copied())
                .collect();
            root_end = 4 + possible.len();
        }
    }
    if let Some(at) = colon.filter(|&at| at > 0)
        && device.is_empty()
        && !path.first().is_some_and(|&c| is_separator(c))
        && is_reserved_name(&path, Some(at))
    {
        device = path.get(..=at).unwrap_or_default().to_vec();
        root_end = at + 1;
    }
    let mut tail = fold(&text(path.get(root_end..).unwrap_or_default()), !absolute);
    if tail.is_empty() && !absolute {
        tail.push('.');
    }
    if !tail.is_empty() && path.last().is_some_and(|&c| is_separator(c)) {
        tail.push('\\');
    }
    let device = text(&device);
    // A relative path must not come out as one Windows would read as absolute.
    if !absolute && device.is_empty() && colon.is_some() {
        let b = tail.as_bytes();
        if b.first().is_some_and(u8::is_ascii_alphabetic) && b.get(1) == Some(&b':') {
            return format!(".\\{tail}");
        }
        let mut index = colon;
        while let Some(at) = index {
            if at == len - 1 || path.get(at + 1).is_some_and(|&c| is_separator(c)) {
                return format!(".\\{tail}");
            }
            index = colon_from(at + 1);
        }
    }
    if is_reserved_name(&path, colon) {
        return format!(".\\{device}{tail}");
    }
    if absolute {
        format!("{device}\\{tail}")
    } else {
        format!("{device}{tail}")
    }
}

/// `path.win32.join(...parts)`.
pub fn join(parts: &[&str]) -> String {
    let parts: Vec<Vec<u16>> = parts
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| p.encode_utf16().collect())
        .collect();
    let Some(first) = parts.first() else {
        return ".".to_owned();
    };
    let mut joined = parts.join(&BACKSLASH);

    // Two leading separators would read as a UNC path, unless the first part is one.
    let mut needs_replace = true;
    let mut slashes = 0;
    if is_separator(at(first, 0)) {
        slashes += 1;
        if first.len() > 1 && is_separator(at(first, 1)) {
            slashes += 1;
            if first.len() > 2 {
                if is_separator(at(first, 2)) {
                    slashes += 1;
                } else {
                    needs_replace = false;
                }
            }
        }
    }
    if needs_replace {
        while slashes < joined.len() && is_separator(at(&joined, slashes)) {
            slashes += 1;
        }
        if slashes >= 2 {
            let mut replaced = vec![BACKSLASH];
            replaced.extend_from_slice(joined.get(slashes..).unwrap_or_default());
            joined = replaced;
        }
    }

    // A reserved device name skips the normalisation.
    let reserved = joined
        .split(|u| *u == BACKSLASH)
        .filter(|part| !part.is_empty())
        .any(|part| {
            part.iter()
                .position(|&c| c == COLON)
                .is_some_and(|colon| is_reserved_name(part, Some(colon)))
        });
    if reserved {
        let replaced: Vec<u16> = joined
            .iter()
            .map(|&u| if u == u16::from(b'/') { BACKSLASH } else { u })
            .collect();
        return text(&replaced);
    }
    normalize(&text(&joined))
}

/// `path.win32.dirname(path)`.
pub fn dirname(path: &str) -> String {
    let path_units: Vec<u16> = path.encode_utf16().collect();
    let p = &path_units[..];
    let len = p.len();
    if len == 0 {
        return ".".to_owned();
    }
    let mut root_end: Option<usize> = None;
    let mut offset = 0;
    let code = at(p, 0);
    if len == 1 {
        return if is_separator(code) {
            path.to_owned()
        } else {
            ".".to_owned()
        };
    }
    if is_separator(code) {
        root_end = Some(1);
        offset = 1;
        if is_separator(at(p, 1)) {
            let mut j = 2;
            let mut last = j;
            while j < len && !is_separator(at(p, j)) {
                j += 1;
            }
            if j < len && j != last {
                last = j;
                while j < len && is_separator(at(p, j)) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_separator(at(p, j)) {
                        j += 1;
                    }
                    if j == len {
                        return path.to_owned();
                    }
                    if j != last {
                        root_end = Some(j + 1);
                        offset = j + 1;
                    }
                }
            }
        }
    } else if is_letter(code) && at(p, 1) == COLON {
        let end = if len > 2 && is_separator(at(p, 2)) {
            3
        } else {
            2
        };
        root_end = Some(end);
        offset = end;
    }

    let mut end = None;
    let mut matched_slash = true;
    for i in (offset..len).rev() {
        if is_separator(at(p, i)) {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end.or(root_end) {
        Some(end) => text(p.get(..end).unwrap_or_default()),
        None => ".".to_owned(),
    }
}

/// `path.win32.basename(path)`, without a suffix argument.
pub fn basename(path: &str) -> &str {
    let drive = match path.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => 2,
        _ => 0,
    };
    let rest = path.get(drive..).unwrap_or_default();
    let trimmed = rest.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed)
}

/// `path.win32.extname(path)`: from the last dot of the last name, unless that dot starts the
/// name, and nothing for `..`.
pub fn extname(path: &str) -> &str {
    let name = basename(path);
    match name.rfind('.') {
        Some(at) if at > 0 && name != ".." => name.get(at..).unwrap_or_default(),
        _ => "",
    }
}

/// `path.win32.toNamespacedPath(path)`, which Node's `fs` calls apply to every path.
pub fn to_namespaced_path(path: &str, cwd: impl Fn() -> String) -> String {
    if path.is_empty() {
        return String::new();
    }
    let resolved = resolve(&[path], cwd);
    let units: Vec<u16> = resolved.encode_utf16().collect();
    if units.len() <= 2 {
        return path.to_owned();
    }
    if at(&units, 0) == BACKSLASH {
        if at(&units, 1) == BACKSLASH
            && ![u16::from(b'?'), u16::from(b'.')].contains(&at(&units, 2))
        {
            return format!("\\\\?\\UNC\\{}", resolved.get(2..).unwrap_or_default());
        }
    } else if is_letter(at(&units, 0)) && at(&units, 1) == COLON && at(&units, 2) == BACKSLASH {
        return format!("\\\\?\\{resolved}");
    }
    resolved
}
