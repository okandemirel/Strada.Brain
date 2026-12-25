//! Node's `path` module: the functions here as they behave on POSIX, [`win32`] as on Windows.
//! Node's own is not the system's: `join` and `resolve` fold `..` as text, without looking at
//! links.

/// `path.isAbsolute(p)`.
pub fn is_absolute(p: &str) -> bool {
    p.starts_with('/')
}

/// The segments of `p` with `.` and empty ones dropped and `..` folded into the one before. A
/// `..` with nothing before it stays when `above_root`.
fn fold(p: &str, above_root: bool) -> String {
    let mut out: Vec<&str> = Vec::new();
    for segment in p.split('/') {
        match segment {
            "" | "." => {}
            ".." if out.last().is_some_and(|last| *last != "..") => {
                out.pop();
            }
            ".." if above_root => out.push(".."),
            ".." => {}
            name => out.push(name),
        }
    }
    out.join("/")
}

/// `path.normalize(p)`: a trailing separator stays.
pub fn normalize(p: &str) -> String {
    if p.is_empty() {
        return ".".to_owned();
    }
    let absolute = is_absolute(p);
    let trailing = p.ends_with('/');
    let mut out = fold(p, !absolute);
    if out.is_empty() {
        return match (absolute, trailing) {
            (true, _) => "/",
            (false, true) => "./",
            (false, false) => ".",
        }
        .to_owned();
    }
    if trailing {
        out.push('/');
    }
    if absolute {
        out.insert(0, '/');
    }
    out
}

/// `path.join(...parts)`.
pub fn join(parts: &[&str]) -> String {
    let joined = parts
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    normalize(&joined)
}

/// `path.resolve(...parts)` for a process standing in `cwd()`, which is asked only when no part
/// is absolute.
pub fn resolve(parts: &[&str], cwd: impl FnOnce() -> String) -> String {
    let mut resolved = String::new();
    let mut absolute = false;
    for part in parts.iter().rev().filter(|part| !part.is_empty()) {
        resolved = format!("{part}/{resolved}");
        absolute = is_absolute(part);
        if absolute {
            break;
        }
    }
    if !absolute {
        let cwd = cwd();
        if !cwd.is_empty() {
            resolved = format!("{cwd}/{resolved}");
            absolute = is_absolute(&cwd);
        }
    }
    let out = fold(&resolved, !absolute);
    match (absolute, out.is_empty()) {
        (true, _) => format!("/{out}"),
        (false, true) => ".".to_owned(),
        (false, false) => out,
    }
}

/// `path.relative(from, to)` for a process standing in `cwd()`.
pub fn relative(from: &str, to: &str, cwd: impl Fn() -> String) -> String {
    if from == to {
        return String::new();
    }
    let (from, to) = (resolve(&[from], &cwd), resolve(&[to], &cwd));
    let names = |p: &str| -> Vec<String> {
        p.split('/')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let (from, to) = (names(&from), names(&to));
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut steps = vec![".."; from.len() - common];
    steps.extend(to.iter().skip(common).map(String::as_str));
    steps.join("/")
}

pub mod win32;

/// `p` without its trailing separators.
fn trimmed(p: &str) -> &str {
    p.trim_end_matches('/')
}

/// `path.dirname(p)`.
pub fn dirname(p: &str) -> String {
    if p.is_empty() {
        return ".".to_owned();
    }
    let rooted = is_absolute(p);
    // The separator that ends the parent: the last one before the last name, the first
    // character excepted.
    let mut after_first = p.chars();
    let skipped = after_first.next().map_or(0, char::len_utf8);
    match trimmed(after_first.as_str())
        .rfind('/')
        .map(|at| at + skipped)
    {
        None if rooted => "/".to_owned(),
        None => ".".to_owned(),
        Some(1) if rooted => "//".to_owned(),
        Some(end) => p.get(..end).unwrap_or_default().to_owned(),
    }
}

/// `path.basename(p)`, without a suffix argument.
pub fn basename(p: &str) -> &str {
    let p = trimmed(p);
    p.rsplit('/').next().unwrap_or(p)
}

/// `path.extname(p)`: from the last dot of the last name, unless that dot starts the name, and
/// nothing for `..`.
pub fn extname(p: &str) -> &str {
    let name = basename(p);
    match name.rfind('.') {
        Some(at) if at > 0 && name != ".." => name.get(at..).unwrap_or_default(),
        _ => "",
    }
}
