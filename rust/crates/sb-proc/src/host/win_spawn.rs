//! What libuv does to the words of a spawn on Windows before `CreateProcessW`
//! (`deps/uv/src/win/process.c`): the command line and the environment block; the search for the program
//! is `sb_log::win_program`. Text only, so it is tested on every platform.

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

/// `make_program_args`, without `windowsVerbatimArguments`.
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

#[cfg(test)]
mod tests {
    use super::*;
    use sb_log::win_program::search_path;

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
