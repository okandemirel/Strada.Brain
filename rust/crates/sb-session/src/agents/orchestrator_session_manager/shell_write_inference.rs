//! Did a write happen after a refusal? Positive evidence of a mutation, or nothing: a shell
//! command counts only when some segment that provably succeeded provably mutates.

use std::cell::RefCell;
use std::thread::LocalKey;

use sb_js::json::Value;
use sb_js::{Captures, DepthGuard, JsError, JsString, Regex, trim};

use crate::agents::message::{
    Message, content, is, member, nullish, property, role_is, type_error,
};

/// Where the original runs out of stack on a chain of wrappers.
const MAX_WRAPPER_DEPTH: usize = 1_310;

/// One literal pattern of the original.
#[derive(Clone, Copy)]
struct Pattern(&'static LocalKey<RefCell<Regex>>);

macro_rules! re {
    ($source:expr, $flags:expr) => {{
        thread_local! {
            static PATTERN: RefCell<Regex> =
                RefCell::new(Regex::new($source, $flags).expect("the original's pattern"));
        }
        Pattern(&PATTERN)
    }};
}

impl Pattern {
    fn test(self, input: &str) -> Result<bool, JsError> {
        self.0.with_borrow_mut(|r| {
            r.set_last_index(0);
            r.test(input)
        })
    }

    fn exec(self, input: &str) -> Result<Option<Captures>, JsError> {
        self.0.with_borrow_mut(|r| {
            r.set_last_index(0);
            r.exec(input)
        })
    }

    fn replace(self, input: &str, replacement: &str) -> Result<String, JsError> {
        self.0.with_borrow_mut(|r| {
            r.set_last_index(0);
            r.replace(input, replacement)
        })
    }

    fn split(self, input: &str) -> Result<Vec<String>, JsError> {
        let parts = self.0.with_borrow(|r| r.split(input))?;
        Ok(parts.into_iter().map(Option::unwrap_or_default).collect())
    }
}

fn group(found: &Captures, index: usize) -> &str {
    found
        .groups
        .get(index)
        .and_then(Option::as_deref)
        .unwrap_or_default()
}

/// Names that mean a tool changes things, used when the caller has no tool metadata. An unknown
/// name is not a writer.
pub(super) fn default_is_write_capable(tool_name: &str) -> bool {
    let write = re!(
        r"(^|_)(write|edit|create|delete|remove|move|rename|generate|bind|manage|apply|install|exec|run|commit|save|set|update|patch|stash|import|link|regenerate|prerender|push|pull|append|init|sync|index|switch|automation|place|checkout|merge|rebase|reset|tag|branch|clone|fetch|upload|record|capture|bake|convert|add)(_|$)",
        "iu"
    );
    let read = re!(
        r"(^|_)(read|search|list|glob|grep|status|analyze|analyse|inspect|get|find|lookup|query|verify|diff|log|stats|quality|measure|show|plan|ask|speech|build|test)(_|$)",
        "iu"
    );
    // A name is short: the engine cannot run out of stack on it.
    write.test(tool_name).unwrap_or(false) && !read.test(tool_name).unwrap_or(false)
}

/// Drop `# …` comments: a `#` that starts a word outside quotes runs to the end of the line.
fn strip_shell_comments(command: &[char]) -> Result<String, JsError> {
    let boundary = re!(r"[\s;|&(]", "u");
    let mut out = String::new();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while let Some(&ch) = command.get(i) {
        let next = command.get(i + 1);
        match quote {
            None => {
                if ch == '\\' {
                    out.push(ch);
                    out.extend(next);
                    i += 2;
                    continue;
                }
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                } else if ch == '#' {
                    let starts_word = match i.checked_sub(1).and_then(|p| command.get(p)) {
                        None => true,
                        Some(&before) => boundary.test(&before.to_string())?,
                    };
                    if starts_word {
                        let newline = command.iter().skip(i).position(|&c| c == '\n');
                        let Some(newline) = newline else { break };
                        i += newline; // the newline itself still separates statements
                        continue;
                    }
                }
                out.push(ch);
            }
            Some(open) => {
                if open == '"' && ch == '\\' {
                    out.push(ch);
                    out.extend(next);
                    i += 2;
                    continue;
                }
                if ch == open {
                    quote = None;
                }
                out.push(ch);
            }
        }
        i += 1;
    }
    Ok(out)
}

#[derive(Debug)]
struct ShellWord {
    text: String,
    quoted: bool,
    /// An unquoted `;`, `|`, `&`, newline or bracket: not a word, a boundary.
    structural: bool,
}

/// Split into shell words, unquoting as the shell would; quotes concatenate.
fn shell_words(command: &str) -> Vec<ShellWord> {
    let chars: Vec<char> = command.chars().collect();
    let mut words = Vec::new();
    let (mut text, mut quoted, mut started) = (String::new(), false, false);
    macro_rules! flush {
        () => {
            if started {
                words.push(ShellWord {
                    text: std::mem::take(&mut text),
                    quoted,
                    structural: false,
                });
            }
            (quoted, started) = (false, false);
        };
    }
    let mut i = 0;
    while let Some(&ch) = chars.get(i) {
        if ch == '\'' {
            let close = chars
                .iter()
                .skip(i + 1)
                .position(|&c| c == '\'')
                .map_or(chars.len(), |p| i + 1 + p);
            text.extend(chars.get(i + 1..close).unwrap_or_default());
            (quoted, started) = (true, true);
            i = close + 1;
            continue;
        }
        if ch == '"' {
            let mut j = i + 1;
            while let Some(&c) = chars.get(j).filter(|&&c| c != '"') {
                match chars.get(j + 1) {
                    Some(&escaped @ ('$' | '`' | '"' | '\\' | '\n')) if c == '\\' => {
                        text.push(escaped);
                        j += 1;
                    }
                    _ => text.push(c),
                }
                j += 1;
            }
            (quoted, started) = (true, true);
            i = j + 1;
            continue;
        }
        if ch == '\\' {
            text.extend(chars.get(i + 1));
            started = true;
            i += 2;
            continue;
        }
        if ch == ' ' || ch == '\t' {
            flush!();
        } else if ";|&\n(){}<>".contains(ch) {
            flush!();
            words.push(ShellWord {
                text: ch.to_string(),
                quoted: false,
                structural: true,
            });
        } else {
            text.push(ch);
            started = true;
        }
        i += 1;
    }
    if started {
        words.push(ShellWord {
            text,
            quoted,
            structural: false,
        });
    }
    words
}

/// What a command that is `sh -c "…"` runs.
enum Wrapper {
    /// Not a plain wrapper: ordinary shell.
    None,
    /// A wrapper that proves nothing.
    Proves,
    Body(String),
}

fn shell_wrapper_body(raw: &str) -> Result<Wrapper, JsError> {
    let words = shell_words(raw);
    if words.iter().any(|w| w.structural) {
        return Ok(Wrapper::None);
    }
    let program = re!(r"^(?:\S*\/)?(?:sh|bash|zsh|dash|ksh)$", "u");
    match words.first() {
        Some(first) if !first.quoted && program.test(&first.text)? => {}
        _ => return Ok(Wrapper::None),
    }
    let dash_o = re!(r"^[-+]o$", "u");
    let dash_c = re!(r"^-[a-zA-Z]*c[a-zA-Z]*$", "u");
    let mut i = 1;
    let mut runs_string = false;
    while let Some(word) = words.get(i) {
        if word.quoted || !word.text.starts_with('-') {
            break;
        }
        if word.text == "--" {
            i += 1;
            break;
        }
        if word.text.contains('n') || dash_o.test(&word.text)? {
            return Ok(Wrapper::Proves);
        }
        runs_string |= dash_c.test(&word.text)?;
        i += 1;
    }
    if !runs_string {
        return Ok(Wrapper::None);
    }
    Ok(words
        .get(i)
        .map_or(Wrapper::Proves, |body| Wrapper::Body(body.text.clone())))
}

/// Which `&&`/`||`-joined segments of the last statement provably ran and succeeded, given the
/// whole command exited 0.
fn provably_succeeded_segments(statement: &str) -> Result<Vec<String>, JsError> {
    let parts = re!(r"\s*(&&|\|\|)\s*", "u").split(statement)?;
    let segments: Vec<&str> = parts.iter().step_by(2).map(|s| trim(s)).collect();
    let ops: Vec<&String> = parts.iter().skip(1).step_by(2).collect();
    let is_false = re!(r"^(?:false|!\s+true)$", "u");
    let any_false = |held: &[&str]| -> Result<bool, JsError> {
        for segment in held {
            if is_false.test(segment)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let non_empty = |held: &[&str]| {
        held.iter()
            .filter(|s| !s.is_empty())
            .map(|s| (*s).to_owned())
            .collect::<Vec<_>>()
    };
    let Some(last_or) = ops.iter().rposition(|op| *op == "||") else {
        return Ok(if any_false(&segments)? {
            Vec::new()
        } else {
            non_empty(&segments)
        });
    };
    let tail = segments.get(last_or + 2..).unwrap_or_default();
    if any_false(tail)? {
        return Ok(Vec::new());
    }
    let mut held = Vec::new();
    if last_or == 0 && is_false.test(segments.first().copied().unwrap_or_default())? {
        held.push(segments.get(1).copied().unwrap_or_default());
    }
    held.extend_from_slice(tail);
    Ok(non_empty(&held))
}

/// `mutatesSomething({ command })`.
fn command_mutates(command: &str, depth: &mut DepthGuard) -> Result<bool, JsError> {
    // Each level unwraps a wrapper, `find -exec` or `xargs` of a shorter command.
    depth.enter(|depth| mutates_at(command, depth))?
}

fn mutates_at(command: &str, depth: &mut DepthGuard) -> Result<bool, JsError> {
    let trimmed: Vec<char> = trim(command).chars().collect();
    let stripped = strip_shell_comments(&trimmed)?;
    let raw = trim(&stripped);
    // A wrapper runs its body: `sh -c "touch x"` is judged as `touch x`.
    match shell_wrapper_body(raw)? {
        Wrapper::Proves => return Ok(false),
        Wrapper::Body(body) => return command_mutates(&body, depth),
        Wrapper::None => {}
    }
    // Syntax this inference does not read proves nothing; quoted text is blanked first.
    let structure = re!(r#""((?:[^"\\]|\\.)*)"|(\$?)'([^']*)'"#, "gu")
        .0
        .with_borrow_mut(|r| {
            r.set_last_index(0);
            r.replace_with(raw, |found| {
                let held = sb_js::len16(group(found, 0));
                if group(found, 2).is_empty() {
                    "_".repeat(held)
                } else {
                    format!("$'{}", "_".repeat(held.saturating_sub(2)))
                }
            })
        })?;
    if re!(
        r"[()`]|\{(?!\})|(?<!\{)\}|\$\(|\$'|<<|\\\n|(?:^|[;\n|&]\s*)(?:if|for|while|until|case|function|select)\s|(?:^|[\s;|&])eval(?=[\s;|&]|$)",
        "u"
    )
    .test(&structure)?
        || re!(r"(?<![&>])&(?![&>])", "u").test(&structure)?
    {
        return Ok(false);
    }
    // Quoted text keeps its words and loses its shell characters.
    let unquoted = re!(r#""((?:[^"\\]|\\.)*)"|'([^']*)'"#, "gu")
        .0
        .with_borrow_mut(|r| {
            r.set_last_index(0);
            r.replace_with(raw, |found| {
                let held = match found.groups.get(1).and_then(Option::as_deref) {
                    Some(double) => double,
                    None => group(found, 2),
                };
                held.replace(['<', '>', '|', ';', '&', '\n'], "_")
            })
        })?;
    let unquoted = re!(r"\d*>&\d+", "gu").replace(&unquoted, " ")?;
    // Exit 0 is the last statement's.
    let statements = re!(r"\s*(?:(?<!\\);|\n)+\s*", "u").split(&unquoted)?;
    let Some(last) = statements.iter().map(|s| trim(s)).rfind(|s| !s.is_empty()) else {
        return Ok(false);
    };
    for segment in provably_succeeded_segments(last)? {
        // Of a pipeline only the last stage's status is known.
        let stages = re!(r"\s*\|\s*", "u").split(&segment)?;
        let last = stages.iter().map(|s| trim(s)).rfind(|s| !s.is_empty());
        if let Some(stage) = last
            && stage_mutates(stage, depth)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn mutates_something(input: Option<&Value>) -> Result<bool, JsError> {
    let Some(input) = input else {
        return Ok(true);
    };
    if let Some(action) = input.get("action").and_then(Value::as_str) {
        let read = re!(
            r"^(?:list|show|get|status|info|read|inspect|describe|check)$",
            "iu"
        );
        return Ok(!read.test(&action.to_string_lossy())?);
    }
    match input.get("command").and_then(Value::as_str) {
        Some(command) => command_mutates(
            &command.to_string_lossy(),
            &mut DepthGuard::new(MAX_WRAPPER_DEPTH),
        ),
        None => Ok(true),
    }
}

/// Strip the words that only set up the program; `None` when nothing is left to run or an `env`
/// form is not read here.
fn unwrap_env_prefix<'a>(words: &'a [&'a str]) -> Result<Option<&'a [&'a str]>, JsError> {
    let assignment = re!(r"^[A-Za-z_][A-Za-z0-9_]*=", "u");
    let env = re!(r"^(?:\S*\/)?env$", "u");
    let split_string = re!(r"^-[a-zA-Z]*S", "u");
    let split_long = re!(r"^--split-string", "u");
    let env_operand = re!(r"^-[uC]$", "u");
    let env_operand_long = re!(r"^--(?:unset|chdir)$", "u");
    let command_option = re!(r"^-[pvV]+$", "u");
    let exec_name = re!(r"^-[cl]*a$", "u");
    let exec_option = re!(r"^-[cl]+$", "u");
    let wrappers = re!(r"^(?:sudo|time|nice|nohup)$", "u");
    let mut i = 0;
    while let Some(&word) = words.get(i) {
        if assignment.test(word)? {
            i += 1;
        } else if env.test(word)? {
            i += 1;
            while let Some(&option) = words.get(i) {
                if option == "--" {
                    i += 1;
                    break;
                }
                if assignment.test(option)? {
                    i += 1;
                    continue;
                }
                if !option.starts_with('-') {
                    break;
                }
                if split_string.test(option)? || split_long.test(option)? {
                    return Ok(None);
                }
                if env_operand.test(option)? || env_operand_long.test(option)? {
                    if i + 1 >= words.len() {
                        return Ok(None);
                    }
                    i += 2;
                    continue;
                }
                i += 1;
            }
        } else if word == "command" {
            // Its options are not the program; `-v`/`-V` run nothing.
            i += 1;
            while let Some(&option) = words.get(i) {
                if option == "--" {
                    i += 1;
                    break;
                }
                if !command_option.test(option)? {
                    break;
                }
                if option.contains(['v', 'V']) {
                    return Ok(None);
                }
                i += 1;
            }
        } else if word == "exec" {
            i += 1;
            while let Some(&option) = words.get(i) {
                if option == "--" {
                    i += 1;
                    break;
                }
                if exec_name.test(option)? {
                    if i + 1 >= words.len() {
                        return Ok(None);
                    }
                    i += 2;
                    continue;
                }
                if !exec_option.test(option)? {
                    break;
                }
                i += 1;
            }
        } else if wrappers.test(word)? {
            i += 1;
        } else {
            break;
        }
    }
    Ok(words.get(i..).filter(|rest| !rest.is_empty()))
}

/// Drop redirections and their operands from a program's words.
fn without_redirections<'a>(words: &[&'a str]) -> Result<Vec<&'a str>, JsError> {
    let alone = re!(r"^(?:\d*[<>]{1,2}|&>>?)$", "u");
    let joined = re!(r"^(?:\d*[<>]{1,2}|&>>?)\S", "u");
    let mut out = Vec::new();
    let mut words = words.iter();
    while let Some(&word) = words.next() {
        if alone.test(word)? {
            words.next(); // the operand
        } else if !joined.test(word)? {
            out.push(word);
        }
    }
    Ok(out)
}

/// Does one pipeline stage positively mutate something?
fn stage_mutates(segment: &str, depth: &mut DepthGuard) -> Result<bool, JsError> {
    // A redirection writes, unless to /dev/null or to a variable.
    if re!(r"(?:^|[^<>])>\s*(?!\/dev\/null\b|\$)\S", "u").test(&segment.replace(">>", ">"))? {
        return Ok(true);
    }
    let split: Vec<String> = re!(r"\s+", "u").split(segment)?;
    let split: Vec<&str> = split
        .iter()
        .map(String::as_str)
        .filter(|w| !w.is_empty())
        .collect();
    let Some(words) = unwrap_env_prefix(&split)? else {
        return Ok(false);
    };
    let first = words.first().copied().unwrap_or_default();
    let program = re!(r"\.exe$", "iu").replace(first, "")?;
    let args = words.get(1..).unwrap_or_default();
    let rest = args.join(" ");
    let is_program = |pattern: Pattern| pattern.test(&program);
    let rest_is = |pattern: Pattern| pattern.test(&rest);

    if is_program(re!(r"^(?:\S*\/)?git$", "iu"))? {
        // Leading options: -C dir, -c k=v, --no-pager, --git-dir=…
        let sub = re!(
            r"^(?:(?:-C\s+\S+|-c\s+\S+|--no-pager|--git-dir=\S+|--work-tree=\S+)\s+)*",
            "u"
        )
        .replace(&rest, "")?;
        return re!(
            r"^(?:add|apply|am|checkout|switch|restore|commit|merge|rebase|reset|revert|cherry-pick|clean|mv|rm|stash(?!\s+(?:list|show))|tag\s+(?!-l\b|--list\b|-n\d*\b)\S+|branch\s+(?!-[alrv]|--list|--all|--remotes|--show-current|$)\S+|remote\s+(?:add|remove|rm|rename|set-url)|push|pull|fetch|clone|init|submodule\s+(?:add|update|init)|worktree\s+(?:add|remove|prune)|config(?!\s+--get|\s+--list|\s+-l\b)\s+\S+|notes|filter-branch|gc|prune)\b",
            "iu"
        )
        .test(&sub);
    }
    if is_program(re!(r"^(?:\S*\/)?sed$", "iu"))? {
        return rest_is(re!(r"(?:^|\s)-i\b|(?:^|\s)--in-place\b", "u"));
    }
    if is_program(re!(r"^(?:\S*\/)?find$", "iu"))? {
        if rest_is(re!(r"\s-delete\b", "u"))? {
            return Ok(true);
        }
        // -exec runs a program: it writes only if that program does.
        let exec = re!(r"\s-(?:exec|execdir|ok)\s+(.+?)(?:\s*[;+]|$)", "u").exec(&rest)?;
        return match exec {
            Some(found) => command_mutates(group(&found, 1), depth),
            None => Ok(false),
        };
    }
    if is_program(re!(r"^(?:\S*\/)?dotnet$", "iu"))? {
        return rest_is(re!(
            r"^(?:build|run|new|add|remove|restore|publish|pack|clean|format|tool|workload|nuget\s+(?:add|push|delete)|sln|ef)\b",
            "iu"
        ));
    }
    if is_program(re!(r"^(?:\S*\/)?(?:npm|pnpm|yarn|bun)$", "iu"))? {
        if rest_is(re!(
            r"^(?:install|i|ci|add|remove|uninstall|update|up|link|unlink|publish|version|init|create|dedupe|prune|rebuild|exec|dlx|x)\b",
            "iu"
        ))? {
            return Ok(true);
        }
        // "npm run lint" inspects; "npm run build" writes. The script name decides.
        return match re!(r"^run(?:-script)?\s+(\S+)", "iu").exec(&rest)? {
            Some(found) => re!(
                r"build|gen|generate|create|write|migrate|setup|install|prepare|format|fix|bump|release|compile|bundle|pack",
                "iu"
            )
            .test(group(&found, 1)),
            None => Ok(false),
        };
    }
    if is_program(re!(r"^(?:\S*\/)?(?:npx|bunx)$", "iu"))? {
        return Ok(true);
    }
    if is_program(re!(r"^(?:\S*\/)?curl$", "iu"))? {
        return rest_is(re!(
            r"(?:^|\s)(?:-o|-O|--output|--remote-name|-X\s*(?:POST|PUT|DELETE|PATCH)|-d|--data\S*|-F|--form|-T|--upload-file)\b",
            "u"
        ));
    }
    if is_program(re!(r"^(?:\S*\/)?wget$", "iu"))? {
        return Ok(!rest_is(re!(r"(?:^|\s)--spider\b", "u"))?);
    }
    if is_program(re!(r"^(?:\S*\/)?tar$", "iu"))? {
        let flags = re!(r"\s+", "u")
            .split(&rest)?
            .into_iter()
            .next()
            .unwrap_or_default();
        let long = re!(r"^--(?:extract|create)$", "u").test(&flags)?;
        let short = re!(r"^-?[a-zA-Z]+$", "u").test(&flags)?
            && flags.contains(['x', 'c'])
            && !flags.contains('t');
        return Ok(long || short);
    }
    // xargs: options with operands are consumed with them, so the program after them is judged.
    if is_program(re!(r"^(?:\S*\/)?xargs$", "iu"))? {
        let short = re!(r"^-[nIPLdsaE]$", "u");
        let long = re!(
            r"^--(?:max-args|max-procs|max-lines|delimiter|arg-file|max-chars|eof|replace)$",
            "u"
        );
        let mut i = 0;
        while let Some(&word) = args.get(i) {
            if word == "--" {
                i += 1;
                break;
            }
            if !word.starts_with('-') {
                break;
            }
            if short.test(word)? || long.test(word)? {
                if i + 1 >= args.len() {
                    return Ok(false);
                }
                i += 1;
            }
            i += 1;
        }
        let program = args.get(i..).unwrap_or_default();
        return if program.is_empty() {
            Ok(false)
        } else {
            command_mutates(&program.join(" "), depth)
        };
    }
    // tee with nothing to write to writes nothing; its input redirections are not files.
    if is_program(re!(r"^(?:\S*\/)?tee$", "iu"))? {
        return Ok(without_redirections(args)?
            .iter()
            .any(|w| !w.starts_with('-') && *w != "/dev/null"));
    }
    // touch -c only updates timestamps of files that exist. Options end at `--`.
    if is_program(re!(r"^(?:\S*\/)?touch$", "iu"))? {
        let no_create = re!(r"^(?:-[a-zA-Z]*c[a-zA-Z]*|--no-create)$", "u");
        for word in args.iter().take_while(|w| **w != "--") {
            if no_create.test(word)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if is_program(re!(
        r"^(?:\S*\/)?(?:python(?:\d+(?:\.\d+)?)?|node|perl|ruby)$",
        "iu"
    ))? {
        // An inline body writes only if it holds a write-shaped call.
        let inline = re!(r"(?:^|\s)(?:-c|-e|--eval)\s+([\s\S]+)$", "u").exec(&rest)?;
        return match inline {
            Some(found) => re!(
                r#"\b(?:write_text|write_bytes|writeFileSync|writeFile|appendFileSync|appendFile|copyFileSync|copyFile|unlinkSync|unlink|renameSync|rename|rmSync|rmdirSync|rmdir|mkdirSync|mkdir|makedirs|touch)\s*\(|\bshutil\.(?:copy|copy2|copyfile|copytree|move|rmtree|make_archive|unpack_archive)\s*\(|\bos\.(?:remove|replace)\s*\(|\bopen\s*\([^)]*(?:,|mode\s*=)\s*['"][wax][bt+]*['"]|\.open\s*\(\s*['"][wax][bt+]*['"]|\.to_(?:csv|json|parquet|excel|pickle|hdf|feather)\s*\(|\bnp\.save(?:z|txt|z_compressed)?\s*\(|\b(?:json|pickle)\.dump\s*\(|\btorch\.save\s*\(|\.save\s*\("#,
                "u"
            )
            .test(group(&found, 1)),
            None => Ok(false),
        };
    }
    re!(
        r"^(?:\S*\/)?(?:tee|mv|cp|rm|rmdir|mkdir|touch|chmod|chown|ln|install|truncate|dd|patch|rsync|unzip|make|cargo|go|gradle|\.\/gradlew|gradlew|mvn|msbuild|xcodebuild|unity|unityhub)$",
        "iu"
    )
    .test(&program)
}

/// Did the shell tool's own footer say exit 0? A result that echoes another command, or none,
/// proves nothing.
fn shell_result_exited_zero(units: &JsString, command: Option<&JsString>) -> Result<bool, JsError> {
    let footer = re!(r"^Exit code: (\d+) \| Duration: \d+ms[ \t]*(?=\n|$)", "u");
    let echo = command.map(|c| {
        let mut echo = JsString::from("$ ");
        echo.push(&JsString::from_units(sb_js::trim_units(c.units()).to_vec()));
        echo.push_str("\n");
        echo
    });
    if let Some(rest) = echo.and_then(|echo| units.units().strip_prefix(echo.units())) {
        let found = footer.exec(&JsString::from_units(rest.to_vec()).to_string_lossy())?;
        return Ok(found.is_some_and(|f| sb_js::number::to_number(group(&f, 1)) == 0.0));
    }
    let content = units.to_string_lossy();
    let content = content.as_str();
    if content.starts_with("$ ") {
        return Ok(false);
    }
    // No echo at all: the last footer before the first output marker.
    let marker = re!(r"(?:^|\n)--- (?:stdout|stderr) ---(?:\n|$)", "u").exec(content)?;
    let head = match &marker {
        Some(marker) => sb_js::slice16(content, 0, Some(marker.index as i64)),
        None => content.into(),
    };
    let all = re!(
        r"(?:^|\n)Exit code: (\d+) \| Duration: \d+ms[ \t]*(?=\n|$)",
        "gu"
    );
    let found = all.0.with_borrow(|r| r.match_all(&head))?;
    Ok(found
        .last()
        .is_some_and(|f| sb_js::number::to_number(group(f, 1)) == 0.0))
}

/// What `for … of` says of a value it cannot walk.
fn not_iterable(value: &Value) -> JsError {
    let what = match value {
        Value::Bool(b) => format!("boolean {b}"),
        Value::Number(n) => format!("number {}", sb_js::number::number_to_string(*n)),
        _ => "object".to_owned(),
    };
    type_error(format!(
        "{what} is not iterable (cannot read property Symbol(Symbol.iterator))"
    ))
}

/// The calls of the assistant turns, the last of an id winning.
struct Used<'a> {
    id: &'a Value,
    name: String,
    input: Option<&'a Value>,
}

fn remember<'a>(used: &mut Vec<Used<'a>>, call: &'a Value) {
    let (id, name) = (property(call, "id"), property(call, "name").as_str());
    if let (Value::String(_), Some(name)) = (id, name) {
        let input = property(call, "input");
        let input = matches!(input, Value::Object(_) | Value::Array(_)).then_some(input);
        used.retain(|u| u.id != id);
        used.push(Used {
            id,
            name: name.to_string_lossy(),
            input,
        });
    }
}

/// Did a write-capable tool succeed after the rejection at (`message_index`, `block_index`)?
pub(super) fn write_succeeded_after(
    messages: &[Message],
    message_index: usize,
    block_index: usize,
    is_write_capable: &dyn Fn(&str) -> bool,
) -> Result<bool, JsError> {
    let mut used = Vec::new();
    for message in messages.iter().filter(|m| role_is(m, "assistant")) {
        // A run stores its calls beside a string content.
        let calls = member(message, "tool_calls");
        match calls {
            Value::Array(calls) => calls.iter().for_each(|c| remember(&mut used, c)),
            // A string's characters have no id to remember.
            Value::String(_) => {}
            other if nullish(other) => {}
            other => return Err(not_iterable(other)),
        }
        if let Value::Array(blocks) = content(message) {
            for block in blocks.iter().filter(|b| is(b, "type", "tool_use")) {
                remember(&mut used, block);
            }
        }
    }
    let rejected = sb_js::JsString::from("Self-managed write review rejected");
    let error_word = re!(r"^Error\b", "u");
    for (i, message) in messages.iter().enumerate().skip(message_index) {
        let Value::Array(blocks) = content(message) else {
            continue;
        };
        if !role_is(message, "user") {
            continue;
        }
        let from = if i == message_index {
            block_index + 1
        } else {
            0
        };
        for block in blocks.iter().skip(from) {
            let Some(text) = property(block, "content").as_str() else {
                continue;
            };
            if !is(block, "type", "tool_result")
                || property(block, "is_error").as_bool() == Some(true)
                || text.units().starts_with(rejected.units())
            {
                continue;
            }
            if error_word.test(&text.to_string_lossy())? {
                continue;
            }
            let id = property(block, "tool_use_id");
            let Some(call) = used.iter().find(|u| u.id == id) else {
                continue;
            };
            if !is_write_capable(&call.name) {
                continue;
            }
            // The inference below assumes exit 0; the footer must say so.
            if call.name == "shell_exec" {
                let command = call
                    .input
                    .and_then(|i| i.get("command"))
                    .and_then(Value::as_str);
                if !shell_result_exited_zero(text, command)? {
                    continue;
                }
            }
            if !mutates_something(call.input)? {
                continue;
            }
            return Ok(true);
        }
    }
    Ok(false)
}
