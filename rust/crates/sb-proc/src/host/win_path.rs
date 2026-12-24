//! `path.win32.join` and `path.win32.dirname` of Node's `lib/path.js`, over UTF-16 units.

const BACKSLASH: u16 = b'\\' as u16;
const SLASH: u16 = b'/' as u16;
const COLON: u16 = b':' as u16;
const DOT: u16 = b'.' as u16;

const RESERVED: &[&str] = &[
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

fn is_separator(c: u16) -> bool {
    c == SLASH || c == BACKSLASH
}

fn is_device_root(c: u16) -> bool {
    u8::try_from(c).is_ok_and(|c| c.is_ascii_alphabetic())
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn text(u: &[u16]) -> String {
    String::from_utf16_lossy(u)
}

/// `s.slice(start, end)` for indexes that are not negative.
fn cut(s: &[u16], start: usize, end: usize) -> &[u16] {
    s.get(start.min(s.len())..end.clamp(start.min(s.len()), s.len()))
        .unwrap_or_default()
}

fn at(s: &[u16], i: usize) -> u16 {
    s.get(i).copied().unwrap_or(0)
}

fn index_of(s: &[u16], c: u16, from: usize) -> Option<usize> {
    s.iter().skip(from).position(|u| *u == c).map(|i| i + from)
}

/// `isWindowsReservedName(path, colonIndex)`; a `colonIndex` of -1 slices off the last unit.
fn is_reserved(path: &[u16], colon: Option<usize>) -> bool {
    let end = colon.unwrap_or(path.len().saturating_sub(1));
    RESERVED.contains(&text(cut(path, 0, end)).to_uppercase().as_str())
}

/// `normalizeString` with Windows separators.
fn normalize_string(path: &[u16], allow_above_root: bool) -> Vec<u16> {
    let mut res: Vec<u16> = Vec::new();
    let mut last_segment = 0_i64;
    let mut last_slash = -1_i64;
    let mut dots = 0_i64;
    let mut code = 0;
    for i in 0..=path.len() {
        if i < path.len() {
            code = at(path, i);
        } else if is_separator(code) {
            break;
        } else {
            code = SLASH;
        }
        let here = i as i64;
        if is_separator(code) {
            if last_slash == here - 1 || dots == 1 {
            } else if dots == 2 {
                let ends_in_dots =
                    res.len() >= 2 && last_segment == 2 && res.ends_with(&[DOT, DOT]);
                if !ends_in_dots {
                    if res.len() > 2 {
                        match res.len() as i64 - last_segment - 1 {
                            -1 => {
                                res.clear();
                                last_segment = 0;
                            }
                            keep => {
                                res.truncate(usize::try_from(keep).unwrap_or(0));
                                let slash = res
                                    .iter()
                                    .rposition(|u| *u == BACKSLASH)
                                    .map_or(-1, |p| p as i64);
                                last_segment = res.len() as i64 - 1 - slash;
                            }
                        }
                        last_slash = here;
                        dots = 0;
                        continue;
                    } else if !res.is_empty() {
                        res.clear();
                        last_segment = 0;
                        last_slash = here;
                        dots = 0;
                        continue;
                    }
                }
                if allow_above_root {
                    if !res.is_empty() {
                        res.push(BACKSLASH);
                    }
                    res.extend_from_slice(&[DOT, DOT]);
                    last_segment = 2;
                }
            } else {
                let segment = cut(path, (last_slash + 1) as usize, i);
                if !res.is_empty() {
                    res.push(BACKSLASH);
                }
                res.extend_from_slice(segment);
                last_segment = here - last_slash - 1;
            }
            last_slash = here;
            dots = 0;
        } else if code == DOT && dots != -1 {
            dots += 1;
        } else {
            dots = -1;
        }
    }
    res
}

fn normalize(path: &[u16]) -> Vec<u16> {
    let len = path.len();
    if len == 0 {
        return units(".");
    }
    let mut root_end = 0;
    let mut device: Option<Vec<u16>> = None;
    let mut absolute = false;
    let code = at(path, 0);
    if len == 1 {
        return if code == SLASH {
            units("\\")
        } else {
            path.to_vec()
        };
    }
    if is_separator(code) {
        absolute = true;
        if is_separator(at(path, 1)) {
            let mut j = 2;
            let mut last = j;
            while j < len && !is_separator(at(path, j)) {
                j += 1;
            }
            if j < len && j != last {
                let first = cut(path, last, j);
                last = j;
                while j < len && is_separator(at(path, j)) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_separator(at(path, j)) {
                        j += 1;
                    }
                    if j == len || j != last {
                        let first = text(first);
                        if first == "." || first == "?" {
                            device = Some(units(&format!("\\\\{first}")));
                            root_end = 4;
                            let colon = index_of(path, COLON, 0);
                            let possible = cut(path, 4, colon.map_or(0, |c| c + 1));
                            // `possibleDevice.length - 1` is -1 for an empty one.
                            if is_reserved(possible, possible.len().checked_sub(1)) {
                                let mut name = units("\\\\?\\");
                                name.extend_from_slice(possible);
                                device = Some(name);
                                root_end = 4 + possible.len();
                            }
                        } else if j == len {
                            return units(&format!(
                                "\\\\{first}\\{}\\",
                                text(cut(path, last, len))
                            ));
                        } else {
                            device =
                                Some(units(&format!("\\\\{first}\\{}", text(cut(path, last, j)))));
                            root_end = j;
                        }
                    }
                }
            }
        } else {
            root_end = 1;
        }
    } else if let Some(colon) = index_of(path, COLON, 0).filter(|c| *c > 0) {
        if is_device_root(code) && colon == 1 {
            device = Some(cut(path, 0, 2).to_vec());
            root_end = 2;
            if len > 2 && is_separator(at(path, 2)) {
                absolute = true;
                root_end = 3;
            }
        } else if is_reserved(path, Some(colon)) {
            device = Some(cut(path, 0, colon + 1).to_vec());
            root_end = colon + 1;
        }
    }

    let mut tail = if root_end < len {
        normalize_string(cut(path, root_end, len), !absolute)
    } else {
        Vec::new()
    };
    if tail.is_empty() && !absolute {
        tail = units(".");
    }
    if !tail.is_empty() && is_separator(at(path, len - 1)) {
        tail.push(BACKSLASH);
    }
    let dotted = |tail: &[u16]| {
        let mut out = units(".\\");
        out.extend_from_slice(tail);
        out
    };
    if !absolute && device.is_none() && path.contains(&COLON) {
        if tail.len() >= 2 && is_device_root(at(&tail, 0)) && at(&tail, 1) == COLON {
            return dotted(&tail);
        }
        let mut index = index_of(path, COLON, 0);
        while let Some(i) = index {
            if i == len - 1 || is_separator(at(path, i + 1)) {
                return dotted(&tail);
            }
            index = index_of(path, COLON, i + 1);
        }
    }
    if is_reserved(path, index_of(path, COLON, 0)) {
        let mut rest = device.unwrap_or_default();
        rest.extend_from_slice(&tail);
        return dotted(&rest);
    }
    let mut out = device.unwrap_or_default();
    if absolute {
        out.push(BACKSLASH);
    }
    out.extend_from_slice(&tail);
    out
}

/// `path.win32.join(...parts)`.
pub fn win32_join(parts: &[&str]) -> String {
    let parts: Vec<Vec<u16>> = parts
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| units(p))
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
            replaced.extend_from_slice(cut(&joined, slashes, joined.len()));
            joined = replaced;
        }
    }

    // A reserved device name skips the normalisation.
    let reserved = joined
        .split(|u| *u == BACKSLASH)
        .filter(|part| !part.is_empty())
        .any(|part| index_of(part, COLON, 0).is_some_and(|colon| is_reserved(part, Some(colon))));
    if reserved {
        let replaced: Vec<u16> = joined
            .iter()
            .map(|u| if *u == SLASH { BACKSLASH } else { *u })
            .collect();
        return text(&replaced);
    }
    text(&normalize(&joined))
}

/// `path.win32.dirname(path)`.
pub fn win32_dirname(path: &str) -> String {
    let path_units = units(path);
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
    } else if is_device_root(code) && at(p, 1) == COLON {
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
        Some(end) => text(cut(p, 0, end)),
        None => ".".to_owned(),
    }
}
