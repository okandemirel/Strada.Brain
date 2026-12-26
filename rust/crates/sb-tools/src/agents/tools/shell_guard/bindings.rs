//! Every value the command gives its variables. Order-insensitive on purpose: a loop or a
//! function can run an assignment before a use written above it, so a name holds the union of
//! its environment value and every assignment.

use sb_js::JsError;
use sb_security::security::shell_lexer::ShellWord;

use super::{Bindings, Word, exec, fixed, group, lossy, test, units};
use crate::agents::tools::shell_guard::prepare::word as to_word;

const DECLARERS: [&str; 5] = ["export", "declare", "typeset", "local", "readonly"];
const READERS: [&str; 6] = ["read", "mapfile", "readarray", "getopts", "let", "select"];
const PREFIXES: [&str; 13] = [
    "builtin", "command", "exec", "time", "nohup", "!", "if", "then", "else", "elif", "do",
    "while", "until",
];

fixed!(FUNCTION, r"\bfunction\s|[A-Za-z_][\w-]*\s*\(\s*\)", "");
fixed!(ASSIGNMENT, r"^([A-Za-z_]\w*)(\+?)=", "");
fixed!(NAME, r"^[A-Za-z_]\w*$", "");
fixed!(NAMEREF, r"^-\w*n", "");

/// Records `word` if it is an assignment, into `into` as unknown, else into `assigned`.
fn assignment(
    word: Option<&ShellWord>,
    into_opaque: bool,
    vars: &mut Bindings,
) -> Result<bool, JsError> {
    let Some(word) = word else { return Ok(false) };
    let value = units(&word.value);
    let Some(found) = exec(&ASSIGNMENT, &value)? else {
        return Ok(false);
    };
    let name = lossy(&group(&found, &value, 1).unwrap_or_default());
    let appends = group(&found, &value, 2).is_some_and(|g| !g.is_empty());
    let whole = group(&found, &value, 0).unwrap_or_default().len();
    if into_opaque || appends {
        vars.opaque.insert(name);
    } else {
        // No pathname expansion happens in an assignment; it happens at the use.
        let mut held: Word = to_word(word);
        held.value = value.get(whole..).unwrap_or_default().to_vec();
        held.glob = false;
        vars.assigned.entry(name).or_default().push(held);
    }
    Ok(true)
}

pub(crate) fn bindings(commands: &[Vec<ShellWord>], command: &[u16]) -> Result<Bindings, JsError> {
    let mut vars = Bindings {
        positional: test(&FUNCTION, command)?,
        ..Bindings::default()
    };
    for words in commands {
        let mut at = 0;
        loop {
            let prefix = PREFIXES.contains(&words.get(at).map_or("", |w| w.value.as_str()));
            if !prefix && !assignment(words.get(at), false, &mut vars)? {
                break;
            }
            at += 1;
        }
        let verb = words.get(at).map_or("", |w| w.value.as_str());
        let args = words.get(at + 1..).unwrap_or_default();
        let mut names = Vec::new();
        for w in args {
            if test(&NAME, &units(&w.value))? {
                names.push(w.value.clone());
            }
        }
        if DECLARERS.contains(&verb) {
            let mut nameref = false;
            for w in args {
                if test(&NAMEREF, &units(&w.value))? {
                    nameref = true;
                    break;
                }
            }
            for w in args {
                assignment(Some(w), nameref, &mut vars)?;
            }
            if nameref {
                vars.opaque.extend(names);
            }
        } else if READERS.contains(&verb) {
            vars.opaque.extend(names);
            for w in args {
                assignment(Some(w), true, &mut vars)?;
            }
        } else if verb == "printf" {
            if let Some(v) = args.iter().position(|w| w.value == "-v") {
                vars.opaque.insert(
                    args.get(v + 1)
                        .map_or_else(String::new, |w| w.value.clone()),
                );
            }
        } else if verb == "for" {
            let name = args.first().map_or_else(String::new, |w| w.value.clone());
            if args.get(1).is_some_and(|w| w.value == "in") {
                let list = args.get(2..).unwrap_or_default().iter().map(to_word);
                vars.assigned.entry(name).or_default().extend(list);
            } else {
                vars.opaque.insert(name);
            }
        } else if verb == "eval" || verb == "source" || verb == "." {
            vars.everything = true;
        } else if verb == "set" || verb == "shift" {
            vars.positional = true;
        } else if verb == "cd" || verb == "pushd" || verb == "popd" {
            vars.opaque.insert("PWD".to_owned());
        }
    }
    Ok(vars)
}
