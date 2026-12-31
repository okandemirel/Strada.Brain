//! What libuv does to the words of a spawn on Windows before `CreateProcessW`
//! (`deps/uv/src/win/process.c`): the command line, the environment block and the search for the
//! program. Text only, so it is tested on every platform.

// The lengths here are byte indexes into the text.
#![allow(clippy::disallowed_methods)]

/// `quote_cmd_arg`.
fn quote(arg: &str, line: &mut String) {
    if arg.is_empty() {
        line.push_str("\"\"");
    } else if !arg.contains([' ', '\t', '"']) {
        line.push_str(arg);
    } else if !arg.contains(['"', '\\']) {
        line.push('"');
        line.push_str(arg);
        line.push('"');
    } else {
        // Backslashes are doubled where a quote follows them, the closing one included.
        let mut reversed = Vec::new();
        let mut quote_hit = true;
        for c in arg.chars().rev() {
            reversed.push(c);
            if quote_hit && c == '\\' {
                reversed.push('\\');
            } else if c == '"' {
                quote_hit = true;
                reversed.push('\\');
            } else {
                quote_hit = false;
            }
        }
        line.push('"');
        line.extend(reversed.into_iter().rev());
        line.push('"');
    }
}

/// `make_program_args`, without `windowsVerbatimArguments`: nothing that spawns through this
/// crate asks for a shell.
pub fn command_line(file: &str, args: &[String]) -> String {
    let mut line = String::new();
    quote(file, &mut line);
    for arg in args {
        line.push(' ');
        quote(arg, &mut line);
    }
    line
}

/// `Name`, as `CompareStringOrdinal` compares it when it ignores case.
fn folded(name: &str) -> Vec<u16> {
    sb_js::to_upper_case(name).encode_utf16().collect()
}

/// The name of a `KEY=value` pair; a name may begin with `=`.
fn name_of(pair: &str) -> &str {
    let at = pair
        .char_indices()
        .skip(1)
        .find(|(_, c)| *c == '=')
        .map(|(at, _)| at);
    at.and_then(|at| pair.get(..at)).unwrap_or(pair)
}

/// The variables libuv gives a child that was given none of their names.
const REQUIRED: [&str; 11] = [
    "HOMEDRIVE",
    "HOMEPATH",
    "LOGONSERVER",
    "PATH",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "USERDOMAIN",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
];

/// `make_program_env`: the pairs sorted by name without case, and the required ones of this
/// process's that are not among them. `own` answers for this process's variables.
pub fn program_env(
    env: &[(String, String)],
    own: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut pairs: Vec<(Vec<u16>, String, String)> = env
        .iter()
        .map(|(key, value)| {
            // An object's key with `=` in it is cut there, as the block is read.
            let pair = format!("{key}={value}");
            let name = name_of(&pair);
            let value = pair.get(name.len() + 1..).unwrap_or_default();
            (folded(name), name.to_owned(), value.to_owned())
        })
        .collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    for name in REQUIRED {
        let key = folded(name);
        if let Err(at) = pairs.binary_search_by(|pair| pair.0.cmp(&key))
            && let Some(value) = own(name)
        {
            pairs.insert(at, (key, name.to_owned(), value));
        }
    }
    pairs
        .into_iter()
        .map(|(_, key, value)| (key, value))
        .collect()
}

/// The `PATH` the program is looked for on: the first of the child's block under that name.
pub fn path_of(env: &[(String, String)]) -> Option<&str> {
    env.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("path"))
        .map(|(_, value)| value.as_str())
}

/// `search_path_join_test`.
fn joined(dir: &str, name: &str, ext: &str, cwd: &str) -> String {
    let separator = |c: Option<char>| matches!(c, Some('\\' | '/'));
    let mut chars = dir.chars();
    let (first, second, third) = (chars.next(), chars.next(), chars.next());
    let mut dir = dir;
    let cwd: &str = if third.is_some() && separator(first) && separator(second) {
        ""
    } else if separator(first) {
        cwd.get(..2).unwrap_or(cwd)
    } else if second == Some(':') && !separator(third) {
        // `D:some\file`: the working directory where it is on that drive.
        let same = cwd
            .get(..2)
            .zip(dir.get(..2))
            .is_some_and(|(a, b)| folded(a) == folded(b));
        if same {
            dir = dir.get(2..).unwrap_or_default();
            cwd
        } else {
            ""
        }
    } else if third.is_some() && second == Some(':') {
        ""
    } else {
        cwd
    };
    let mut out = cwd.to_owned();
    if !out.is_empty() && !out.ends_with(['\\', '/', ':']) {
        out.push('\\');
    }
    out.push_str(dir);
    if !dir.is_empty() && !out.ends_with(['\\', '/', ':']) {
        out.push('\\');
    }
    out.push_str(name);
    if !ext.is_empty() {
        if !name.is_empty() && !out.ends_with('.') {
            out.push('.');
        }
        out.push_str(ext);
    }
    out
}

/// `path_search_walk_ext`: the name itself where it has an extension, then `.com`, then `.exe`.
fn walk_extensions(
    dir: &str,
    name: &str,
    cwd: &str,
    has_extension: bool,
    is_file: &dyn Fn(&str) -> bool,
) -> Option<String> {
    has_extension
        .then_some("")
        .into_iter()
        .chain(["com", "exe"])
        .map(|ext| joined(dir, name, ext, cwd))
        .find(|candidate| is_file(candidate))
}

/// The folders of a `PATH` value, as `search_path` slices it: a quoted one may hold `;`.
fn folders(path: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = path;
    while !rest.is_empty() {
        let after_quote = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => rest
                .get(1..)
                .and_then(|inside| inside.find(quote))
                .map_or(rest.len(), |at| at + 1),
            _ => 0,
        };
        let end = rest
            .get(after_quote..)
            .and_then(|tail| tail.find(';'))
            .map_or(rest.len(), |at| after_quote + at);
        let mut folder = rest.get(..end).unwrap_or_default();
        rest = rest.get(end + 1..).unwrap_or_default();
        if folder.is_empty() {
            continue;
        }
        folder = folder.strip_prefix(['"', '\'']).unwrap_or(folder);
        folder = folder.strip_suffix(['"', '\'']).unwrap_or(folder);
        out.push(folder);
    }
    out
}

/// `search_path`. `look_in_cwd` is `NeedCurrentDirectoryForExePathW`.
pub fn search_path(
    file: &str,
    cwd: &str,
    path: Option<&str>,
    look_in_cwd: bool,
    is_file: &dyn Fn(&str) -> bool,
) -> Option<String> {
    if file.is_empty() || file == "." {
        return None;
    }
    let name_at = file.rfind(['\\', '/', ':']).map_or(0, |at| at + 1);
    let (dir, name) = file.split_at_checked(name_at)?;
    let has_extension = name.find('.').is_some_and(|dot| dot + 1 < name.len());
    if !dir.is_empty() {
        return walk_extensions(dir, name, cwd, has_extension, is_file);
    }
    if look_in_cwd && let Some(found) = walk_extensions("", file, cwd, has_extension, is_file) {
        return Some(found);
    }
    folders(path?)
        .into_iter()
        .find_map(|folder| walk_extensions(folder, file, cwd, has_extension, is_file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_as_libuv_does() {
        for (given, written) in [
            ("", r#""""#),
            ("plain", "plain"),
            (r"hello\world", r"hello\world"),
            ("a b", r#""a b""#),
            (r#"hello"world"#, r#""hello\"world""#),
            (r#"hello""world"#, r#""hello\"\"world""#),
            (r#"hello\"world"#, r#""hello\\\"world""#),
            (r#"hello\\"world"#, r#""hello\\\\\"world""#),
            (r"hello world\", r#""hello world\\""#),
        ] {
            let mut line = String::new();
            quote(given, &mut line);
            assert_eq!(line, written, "{given:?}");
        }
        assert_eq!(command_line("git", &["a b".to_owned()]), r#"git "a b""#);
    }

    fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
        of.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn sorts_the_block_and_adds_what_windows_needs() {
        let own = |name: &str| (name == "SYSTEMROOT" || name == "PATH").then(|| "own".to_owned());
        let given = pairs(&[("b_", "1"), ("Ba", "2"), ("Path", "given"), ("A", "3")]);
        assert_eq!(
            program_env(&given, own),
            pairs(&[
                ("A", "3"),
                ("Ba", "2"),
                ("b_", "1"),
                ("Path", "given"),
                ("SYSTEMROOT", "own"),
            ]),
        );
        assert_eq!(path_of(&given), Some("given"));
    }

    #[test]
    fn looks_for_a_program_as_libuv_does() {
        let found = |file: &str, path: &str, there: &[&str]| {
            search_path(file, r"C:\work", Some(path), true, &|candidate| {
                there.contains(&candidate)
            })
        };
        let path = r#";"C:\a;b";D:\tools\;rel"#;
        assert_eq!(
            found("git", path, &[r"C:\a;b\git.exe", r"D:\tools\git.com"]),
            Some(r"C:\a;b\git.exe".to_owned())
        );
        assert_eq!(
            found("git", path, &[r"D:\tools\git.com", r"D:\tools\git.exe"]),
            Some(r"D:\tools\git.com".to_owned())
        );
        assert_eq!(
            found("run.sh", path, &[r"C:\work\rel\run.sh"]),
            Some(r"C:\work\rel\run.sh".to_owned())
        );
        // An extension it does not have is added, never replaced; `.cmd` is not tried.
        assert_eq!(found("npm", path, &[r"D:\tools\npm.cmd"]), None);
        assert_eq!(
            found(r".\x", path, &[r"C:\work\.\x.exe"]),
            Some(r"C:\work\.\x.exe".to_owned())
        );
        assert_eq!(
            found(r"\x\y.exe", path, &[r"C:\x\y.exe"]),
            Some(r"C:\x\y.exe".to_owned())
        );
        assert_eq!(
            found("here", path, &[r"C:\work\here.exe"]),
            Some(r"C:\work\here.exe".to_owned())
        );
        assert_eq!(found(".", path, &[]), None);
    }
}
