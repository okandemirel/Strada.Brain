//! Small pieces of JavaScript text and path handling the modules share.

use sb_log::runtime_paths::safe_current_working_directory;

/// `text.split(/\r?\n/)`.
pub(crate) fn split_lines(text: &str) -> Vec<&str> {
    let mut parts = text.split('\n').peekable();
    let mut lines = Vec::new();
    while let Some(part) = parts.next() {
        lines.push(match parts.peek() {
            Some(_) => part.strip_suffix('\r').unwrap_or(part),
            None => part,
        });
    }
    lines
}

/// `path.join(a, b, …)`.
pub(crate) fn join(parts: &[&str]) -> String {
    sb_js::path::join(parts)
}

/// `path.relative(from, to)`.
pub(crate) fn relative(from: &str, to: &str) -> String {
    sb_js::path::relative(from, to, || safe_current_working_directory("/"))
}

/// `path.resolve(a, b, …)`.
pub(crate) fn resolve(parts: &[&str]) -> String {
    sb_js::path::resolve(parts, || safe_current_working_directory("/"))
}

/// `path.basename(p, ext)`.
pub(crate) fn basename_without<'a>(p: &'a str, ext: &str) -> &'a str {
    let base = sb_js::path::basename(p);
    match base.strip_suffix(ext) {
        Some(stem) if !stem.is_empty() || base == p => stem,
        _ => base,
    }
}

/// `readFileSync(path, "utf-8")`.
pub(crate) fn read_utf8(path: &str) -> std::io::Result<String> {
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
}

/// `existsSync(path)`.
pub(crate) fn exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

/// `[...items].sort()`.
pub(crate) fn sort_strings(items: &mut [String]) {
    items.sort_by(|a, b| sb_js::cmp16(a, b));
}

/// `n === 1 ? "" : "s"`.
pub(crate) fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// `realpath` as Node gives it: without the `\\?\` that `canonicalize` puts before a Windows path.
pub(crate) fn real_path(p: &str) -> Option<String> {
    let real = std::fs::canonicalize(p).ok()?;
    let real = real.to_string_lossy();
    if cfg!(windows) {
        if let Some(share) = real.strip_prefix(r"\\?\UNC\") {
            return Some(format!(r"\\{share}"));
        }
        if let Some(plain) = real.strip_prefix(r"\\?\") {
            return Some(plain.to_owned());
        }
    }
    Some(real.into_owned())
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn real_path_has_no_verbatim_prefix() {
        let real = super::real_path(&std::env::temp_dir().to_string_lossy()).unwrap_or_default();
        assert!(!real.is_empty() && !real.starts_with(r"\\?\"), "{real}");
    }
}
