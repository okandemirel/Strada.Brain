//! What `cross-spawn` 7.1.2 does to a command on Windows before Node spawns it, as the SDK's
//! `StdioClientTransport` calls it: the look-up along `PATH` and `PATHEXT` (`which` 2.0.2),
//! shebang lines, and `cmd.exe` for what is no `.exe` or `.com`. Text only, the files asked for
//! through [`Files`], so it is tested on every platform.

use sb_js::path::win32;

/// What the look-up asks the machine.
pub(super) trait Files {
    fn is_file(&self, path: &str) -> bool;
    /// The first 150 bytes, as text.
    fn head(&self, path: &str) -> String;
}

/// What is to be spawned.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Parsed {
    pub(super) command: String,
    pub(super) args: Vec<String>,
    /// The arguments are escaped already (`windowsVerbatimArguments`).
    pub(super) verbatim: bool,
}

/// The variables of this process, by name without case.
pub(super) struct Machine<'a> {
    pub(super) cwd: &'a str,
    pub(super) path_ext: Option<&'a str>,
    pub(super) path: Option<&'a str>,
    pub(super) comspec: Option<&'a str>,
}

fn get<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// `which.sync`: the first candidate that is a file of a listed extension.
fn which(
    command: &str,
    path: &str,
    path_ext: &str,
    files: &dyn Files,
    cwd: &str,
) -> Option<String> {
    let folders: Vec<&str> = if command.contains(['/', '\\']) {
        vec![""]
    } else {
        std::iter::once(cwd).chain(path.split(';')).collect()
    };
    let mut extensions: Vec<&str> = path_ext.split(';').collect();
    if command.contains('.') && extensions.first() != Some(&"") {
        extensions.insert(0, "");
    }
    for folder in folders {
        let folder = folder
            .strip_prefix('"')
            .and_then(|f| f.strip_suffix('"'))
            .unwrap_or(folder);
        let joined = win32::join(&[folder, command]);
        let dotted = command.starts_with(".\\") || command.starts_with("./");
        let base = match command.get(..2) {
            Some(start) if folder.is_empty() && dotted => format!("{start}{joined}"),
            _ => joined,
        };
        for extension in &extensions {
            let candidate = format!("{base}{extension}");
            // `isexe`: the path ends with one of `PATHEXT`, or the list has an empty entry.
            let listed = path_ext.split(';').any(|known| {
                known.is_empty()
                    || sb_js::to_lower_case(&candidate).ends_with(&sb_js::to_lower_case(known))
            });
            let at = win32::resolve(&[&candidate], || cwd.to_owned());
            if listed && files.is_file(&at) {
                return Some(candidate);
            }
        }
    }
    None
}

/// `resolveCommand`, with the child's `PATHEXT` and then with none.
fn resolve_command(
    command: &str,
    env: &[(String, String)],
    machine: &Machine<'_>,
    files: &dyn Files,
) -> Option<String> {
    let set = |value: Option<&str>| value.filter(|v| !v.is_empty()).map(str::to_owned);
    let path = set(get(env, "path"))
        .or_else(|| set(machine.path))
        .unwrap_or_default();
    let path_ext = set(get(env, "pathext"))
        .or_else(|| set(machine.path_ext))
        .unwrap_or_else(|| ".EXE;.CMD;.BAT;.COM".to_owned());
    which(command, &path, &path_ext, files, machine.cwd)
        .or_else(|| which(command, &path, ";", files, machine.cwd))
        .map(|found| win32::resolve(&[&found], || machine.cwd.to_owned()))
}

/// The interpreter a `#!` line names (`shebang-command`).
fn shebang(head: &str) -> Option<String> {
    let line = head.strip_prefix("#!")?;
    let line = line.split(['\n', '\r']).next().unwrap_or_default();
    let line = line.strip_prefix(' ').unwrap_or(line);
    let mut words = line.split(' ');
    let (path, argument) = (words.next().unwrap_or_default(), words.next());
    let binary = path.rsplit('/').next().unwrap_or_default();
    let named = match argument {
        _ if binary == "env" => argument.unwrap_or_default().to_owned(),
        Some(argument) if !argument.is_empty() => format!("{binary} {argument}"),
        _ => binary.to_owned(),
    };
    Some(named).filter(|name| !name.is_empty())
}

fn ends_with_one_of(name: &str, endings: [&str; 2]) -> bool {
    let lower = sb_js::to_lower_case(name);
    endings.iter().any(|ending| lower.ends_with(ending))
}

/// Without the dots and white space Windows takes off a file name.
fn trimmed(name: &str) -> &str {
    name.trim_end_matches(|c: char| c == '.' || c.is_whitespace() || c == '\u{feff}')
}

const LINE_BREAKS: &str =
    "The command and its arguments cannot contain line breaks when executed through cmd.exe";

/// `%VAR%` is expanded even in quotes: an empty part of `%cd%` breaks the name apart.
fn escape_percent(text: &str) -> String {
    text.replace('%', "%%cd:~,%")
}

/// Quoted by the rules of the C runtime, a quote written as `escaped`.
fn quoted(arg: &str, escaped: &str) -> String {
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            backslashes += 1;
            continue;
        }
        if c == '"' {
            out.push_str(&"\\".repeat(backslashes * 2));
            out.push_str(escaped);
        } else {
            out.push_str(&"\\".repeat(backslashes));
            out.push(c);
        }
        backslashes = 0;
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

fn no_line_breaks(text: &str) -> Result<(), String> {
    if text.contains(['\r', '\n']) {
        return Err(LINE_BREAKS.to_owned());
    }
    Ok(())
}

/// `escape.command`, and `escape.batchCommand`, which write the same.
fn command_word(command: &str) -> Result<String, String> {
    no_line_breaks(command)?;
    Ok(format!("\"{}\"", escape_percent(command)))
}

/// `escape.argument`.
fn argument_word(arg: &str) -> Result<String, String> {
    no_line_breaks(arg)?;
    let mut escaped = String::new();
    for c in quoted(arg, "\\\"").chars() {
        if "()][!^\"`<>&|;, *?".contains(c) {
            escaped.push('^');
        }
        escaped.push(c);
    }
    Ok(escape_percent(&escaped))
}

/// `escape.batchArgument`.
fn batch_word(arg: &str) -> Result<String, String> {
    no_line_breaks(arg)?;
    Ok(escape_percent(&quoted(arg, "\"\"")))
}

/// `cross-spawn`'s `parse`, without `options.shell`. `env` is the child's.
///
/// # Errors
///
/// The `TypeError` of a line break in what `cmd.exe` would read.
pub(super) fn parse(
    command: &str,
    args: &[String],
    env: &[(String, String)],
    machine: &Machine<'_>,
    files: &dyn Files,
) -> Result<Parsed, String> {
    let mut command = command.replace('"', "");
    let mut args = args.to_vec();
    let mut file = resolve_command(&command, env, machine, files);
    if let Some(found) = &file
        && let Some(interpreter) = shebang(&files.head(found))
    {
        args.insert(0, found.clone());
        command = interpreter;
        file = resolve_command(&command, env, machine, files);
    }
    if file
        .as_deref()
        .is_some_and(|f| ends_with_one_of(f, [".com", ".exe"]))
    {
        return Ok(Parsed {
            command,
            args,
            verbatim: false,
        });
    }
    let normalized = win32::normalize(&command);
    let batch = match &file {
        Some(file) => ends_with_one_of(trimmed(file), [".bat", ".cmd"]),
        // `foo ` may still run `foo.bat`.
        None => {
            let short = trimmed(&normalized);
            let found = (short != normalized)
                .then(|| resolve_command(short, env, machine, files))
                .flatten();
            ends_with_one_of(&found.unwrap_or_else(|| short.to_owned()), [".bat", ".cmd"])
        }
    };
    let mut line = Vec::with_capacity(args.len() + 1);
    let head = match &file {
        Some(file) if batch => win32::normalize(file),
        _ => normalized,
    };
    line.push(command_word(&head)?);
    for arg in &args {
        line.push(if batch {
            batch_word(arg)?
        } else {
            argument_word(arg)?
        });
    }
    let shell = machine
        .comspec
        .filter(|s| !s.is_empty())
        .unwrap_or("cmd.exe");
    Ok(Parsed {
        command: shell.to_owned(),
        args: ["/d", "/e:on", "/v:off", "/s", "/c"]
            .map(str::to_owned)
            .into_iter()
            .chain([format!("\"{}\"", line.join(" "))])
            .collect(),
        verbatim: true,
    })
}

#[cfg(test)]
mod tests {
    use sb_js::json::Value;
    use sb_replay::{Outcome, assert_replay};

    use super::*;

    #[test]
    fn writes_the_words_as_cross_spawn_does() {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-nodehost/cross-spawn.json");
        let report = assert_replay(&fixture, |case| {
            let given = match &case.input {
                Value::Array(items) => items.first().and_then(Value::as_str),
                _ => None,
            };
            let given = given.map(|g| g.to_string_lossy()).unwrap_or_default();
            let shown = |word: Result<String, String>| match word {
                Ok(word) => Value::from(word.as_str()),
                Err(thrown) => {
                    let mut object = sb_js::json::Object::new();
                    object.insert("thrown", thrown.as_str());
                    object.into()
                }
            };
            Outcome::Ok(match case.op.as_str() {
                "escape" => Value::Array(vec![
                    shown(command_word(&given)),
                    shown(argument_word(&given)),
                    shown(batch_word(&given)),
                ]),
                _ => shebang(&given).map_or(Value::Null, |name| name.as_str().into()),
            })
        });
        assert_eq!(report.total, 1515);
    }

    struct There(&'static [(&'static str, &'static str)]);

    impl Files for There {
        fn is_file(&self, path: &str) -> bool {
            self.0.iter().any(|(at, _)| at.eq_ignore_ascii_case(path))
        }
        fn head(&self, path: &str) -> String {
            let found = self.0.iter().find(|(at, _)| at.eq_ignore_ascii_case(path));
            found.map_or_else(String::new, |(_, head)| (*head).to_owned())
        }
    }

    fn parsed(command: &str, args: &[&str], there: &'static [(&str, &str)]) -> Parsed {
        let machine = Machine {
            cwd: r"C:\work",
            path: Some(r"C:\node;C:\tools"),
            path_ext: Some(".COM;.EXE;.BAT;.CMD"),
            comspec: None,
        };
        let args: Vec<String> = args.iter().map(|&a| a.to_owned()).collect();
        parse(command, &args, &[], &machine, &There(there)).unwrap_or(Parsed {
            command: String::new(),
            args: Vec::new(),
            verbatim: false,
        })
    }

    #[test]
    fn starts_a_program_itself_and_anything_else_through_cmd() {
        let node = parsed("node", &["a b"], &[(r"C:\node\node.EXE", "MZ")]);
        assert_eq!(
            (node.command.as_str(), node.args, node.verbatim),
            ("node", vec!["a b".to_owned()], false)
        );
        let npx = parsed("npx", &["-y", "pkg"], &[(r"C:\node\npx.CMD", "@echo off")]);
        assert_eq!(npx.command, "cmd.exe");
        assert_eq!(
            npx.args,
            [
                "/d",
                "/e:on",
                "/v:off",
                "/s",
                "/c",
                r#"""C:\node\npx.CMD" "-y" "pkg"""#
            ]
        );
        // A `#!` line names what runs the file.
        let script = parsed(
            "serve",
            &[],
            &[
                (r"C:\tools\serve", "#!/usr/bin/env node\n"),
                (r"C:\node\node.EXE", "MZ"),
            ],
        );
        assert_eq!(
            (script.command.as_str(), script.args),
            ("node", vec![r"C:\tools\serve".to_owned()])
        );
        // What is not found is left to `cmd.exe`.
        let unknown = parsed("tools/none", &["x"], &[]);
        assert_eq!(
            unknown.args.last().map(String::as_str),
            Some(r#"""tools\none" ^"x^"""#)
        );
    }
}
