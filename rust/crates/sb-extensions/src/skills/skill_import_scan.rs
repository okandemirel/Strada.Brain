//! `skills/skill-import-scan.ts`: the module specifiers in a workspace skill's code that Node
//! would resolve outside the skill directory.
//!
//! An approval is a hash of the directory, so the module graph the skill runs has to stay
//! inside it: every specifier is a built-in or a literal relative path that stays inside, never
//! enters `.git`, and names a file the scan reads. This is a static text scan that reads the
//! raw source, comments and strings included, and refuses what it cannot settle. Type-only
//! imports and declaration files are exempt. It is not a sandbox.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use sb_js::json::parse;
use sb_js::jsre::{Match, RegExp};
use sb_js::path;
use sb_js::{JsError, to_lower_case};

/// What the scan hashed under the skill root, as `/`-separated paths relative to it: every
/// regular file, and every directory it walked (`""` is the root).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HashedSkillTree {
    pub files: HashSet<String>,
    pub dirs: HashSet<String>,
}

/// Extensions Node (or the tsx loader) runs as module code.
const CODE_EXTENSIONS: [&str; 8] = [".js", ".mjs", ".cjs", ".ts", ".mts", ".cts", ".jsx", ".tsx"];
/// What a specifier may name besides code.
const DATA_EXTENSIONS: [&str; 2] = [".json", ".node"];

/// The TypeScript files tsx loads for a `.js`-family specifier.
fn typescript_twins(ext: &str) -> &'static [&'static str] {
    match ext {
        ".js" => &[".ts", ".tsx"],
        ".jsx" => &[".tsx"],
        ".mjs" => &[".mts"],
        ".cjs" => &[".cts"],
        _ => &[],
    }
}

/// `isBuiltin` of the Node the original runs on: the names that need no `node:` prefix.
const BUILTINS: [&str; 62] = [
    "_http_agent",
    "_http_client",
    "_http_common",
    "_http_incoming",
    "_http_outgoing",
    "_http_server",
    "_tls_common",
    "_tls_wrap",
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

/// Directory names excluded from the trust hash. `node_modules` is not one of them.
pub const HASH_EXCLUDED_DIRS: [&str; 1] = [".git"];

/// The compiled expressions of the module, each as the source writes it.
struct Patterns {
    type_only: RegExp,
    certain_code: RegExp,
    identifier: RegExp,
    identifier_at: RegExp,
    identifier_escape: RegExp,
    string_literal: RegExp,
    whitespace: RegExp,
    line_terminator: RegExp,
    block_close: RegExp,
    unchecked_character: RegExp,
    relative_specifier: RegExp,
    json_token: RegExp,
    declaration_file: RegExp,
    trailing_dots: RegExp,
}

/// The original's loop is a plain `+`. The bound keeps one of millions of characters off the
/// engine's stack, which V8's holds; the callers join matches that touch.
const IDENTIFIER: &str =
    r"(?:[\p{ID_Continue}$\u200c\u200d]|\\u[0-9a-fA-F]{4}|\\u\{[0-9a-fA-F]+\}){1,65536}";

fn compile() -> Result<Patterns, JsError> {
    let re = RegExp::from_str;
    Ok(Patterns {
        type_only: re(
            r#"\b(?:import|export)\s+type\s+(?:\{[\w$\s,]*\}\s*|\*(?:\s*as\s+[\w$]+)?\s*|[\w$]+\s+)from\s*(["'])[^"'\r\n]*\1"#,
            "g",
        )?,
        certain_code: re(
            r#"(\/\/[^\n\r\u2028\u2029]*|\/\*[\s\S]*?\*\/)|("(?:[^"\\\r\n]|\\[\s\S])*"|'(?:[^'\\\r\n]|\\[\s\S])*')|([/`<"']|-->)|[^/`<"'-]+|-"#,
            "y",
        )?,
        identifier: re(IDENTIFIER, "gu")?,
        identifier_at: re(IDENTIFIER, "uy")?,
        identifier_escape: re(r"\\u(?:\{([0-9a-fA-F]+)\}|([0-9a-fA-F]{4}))", "g")?,
        string_literal: re(
            r#""((?:[^"\\\r\n]|\\(?:\r\n|[\s\S]))*)"|'((?:[^'\\\r\n]|\\(?:\r\n|[\s\S]))*)'|`((?:[^`\\]|\\[\s\S])*)`"#,
            "y",
        )?,
        whitespace: re(r"\s+", "y")?,
        line_terminator: re(r"[\n\r\u2028\u2029]", "g")?,
        block_close: re(r"\*\/", "g")?,
        unchecked_character: re(r"[\\%?#\u0000-\u001f\u007f\u2028\u2029]", "")?,
        relative_specifier: re(r"^\.\.?(?:\/|$)", "")?,
        json_token: re(r#""(?:[^"\\]|\\[\s\S])*"|[^\s"]"#, "g")?,
        declaration_file: re(r"\.d\.[cm]?ts$", "i")?,
        trailing_dots: re(r"[. ]+$", "")?,
    })
}

/// A working copy of the compiled patterns (`lastIndex` is per copy).
fn patterns() -> Result<Patterns, JsError> {
    static COMPILED: OnceLock<Result<CompiledOnce, JsError>> = OnceLock::new();
    COMPILED
        .get_or_init(|| compile().map(CompiledOnce))
        .as_ref()
        .map(|c| c.0.copy())
        .map_err(Clone::clone)
}

struct CompiledOnce(Patterns);

impl Patterns {
    fn copy(&self) -> Patterns {
        Patterns {
            type_only: self.type_only.clone(),
            certain_code: self.certain_code.clone(),
            identifier: self.identifier.clone(),
            identifier_at: self.identifier_at.clone(),
            identifier_escape: self.identifier_escape.clone(),
            string_literal: self.string_literal.clone(),
            whitespace: self.whitespace.clone(),
            line_terminator: self.line_terminator.clone(),
            block_close: self.block_close.clone(),
            unchecked_character: self.unchecked_character.clone(),
            relative_specifier: self.relative_specifier.clone(),
            json_token: self.json_token.clone(),
            declaration_file: self.declaration_file.clone(),
            trailing_dots: self.trailing_dots.clone(),
        }
    }
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `re.test(s)` of a pattern with no `g`.
fn test(re: &RegExp, s: &str) -> Result<bool, JsError> {
    let mut re = re.clone();
    re.try_test(&units(s))
}

/// Every match of a `g` expression.
fn all_matches(re: &RegExp, s: &[u16]) -> Result<Vec<Match>, JsError> {
    sb_js::jsre::match_all(s, re)
}

/// `path.relative` of two absolute paths (or of two relative to the process folder).
fn relative(from: &str, to: &str) -> String {
    path::relative(from, to, cwd)
}

pub(crate) fn cwd() -> String {
    std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn is_code_file(p: &Patterns, name: &str) -> Result<bool, JsError> {
    let ext = to_lower_case(path::extname(name));
    Ok(ext.is_empty()
        || (CODE_EXTENSIONS.contains(&ext.as_str()) && !test(&p.declaration_file, name)?))
}

/// Whether the scan checks this file's specifiers: code that runs, extensionless included.
pub fn is_skill_code_file(name: &str) -> Result<bool, JsError> {
    is_code_file(&patterns()?, name)
}

/// Whether `specifier`, loaded from `from_file`, resolves outside `skill_root`, to a file the
/// scan does not read, or to the loader itself. With `hashed`, a relative specifier must also
/// reach something in it.
pub fn specifier_leaves_skill(
    skill_root: &str,
    from_file: &str,
    specifier: &str,
    hashed: Option<&HashedSkillTree>,
) -> Result<bool, JsError> {
    let p = patterns()?;
    leaves(&p, skill_root, from_file, &units(specifier), hashed)
}

fn leaves(
    p: &Patterns,
    skill_root: &str,
    from_file: &str,
    specifier: &[u16],
    hashed: Option<&HashedSkillTree>,
) -> Result<bool, JsError> {
    if p.unchecked_character.clone().try_test(specifier)? {
        return Ok(true);
    }
    let specifier = text(specifier);
    if specifier == "module" || specifier == "node:module" {
        return Ok(true);
    }
    if specifier.starts_with("node:") || BUILTINS.contains(&specifier.as_str()) {
        return Ok(false);
    }
    // A package name, a `#` entry, an absolute path or a URL.
    if !test(&p.relative_specifier, &specifier)? {
        return Ok(true);
    }
    let from = relative(skill_root, &path::dirname(from_file)).replace(path::SEP, "/");
    if path::is_absolute(&from) || from == ".." || from.starts_with("../") {
        return Ok(true);
    }
    // Never above the skill root, not even on the way back in.
    let mut depth: i64 = if from.is_empty() {
        0
    } else {
        from.split('/').count() as i64
    };
    let segments: Vec<&str> = specifier.split('/').collect();
    for segment in &segments {
        if *segment == ".." {
            depth -= 1;
        } else if *segment != "." && !segment.is_empty() {
            depth += 1;
        }
        if depth < 0 {
            return Ok(true);
        }
        // `.git` is found under any letter case, and trailing dots and spaces are dropped.
        let mut trailing = p.trailing_dots.clone();
        let lower = units(&to_lower_case(segment));
        let folded = text(&sb_js::jsre::try_replace(&lower, &mut trailing, &[])?);
        if HASH_EXCLUDED_DIRS.contains(&folded.as_str()) {
            return Ok(true);
        }
    }
    let last = segments.last().copied().unwrap_or_default();
    if !is_code_file(p, last)?
        && !DATA_EXTENSIONS.contains(&to_lower_case(path::extname(last)).as_str())
    {
        return Ok(true);
    }
    let Some(hashed) = hashed else {
        return Ok(false);
    };
    let joined = path::posix::join(&[&from, &specifier]);
    let target = path::posix::normalize(&joined);
    let target = target.trim_end_matches('/');
    Ok(!reaches_hashed(
        hashed,
        if target == "." { "" } else { target },
    ))
}

/// Whether the loader, given `target`, reaches something the scan hashed.
fn reaches_hashed(hashed: &HashedSkillTree, target: &str) -> bool {
    if hashed.files.contains(target) || hashed.dirs.contains(target) {
        return true;
    }
    for ext in CODE_EXTENSIONS.iter().chain(DATA_EXTENSIONS.iter()) {
        if hashed.files.contains(&format!("{target}{ext}")) {
            return true;
        }
    }
    let ext = path::extname(target);
    let stem = target.strip_suffix(ext).unwrap_or(target);
    typescript_twins(ext)
        .iter()
        .any(|twin| hashed.files.contains(&format!("{stem}{twin}")))
}

/// The leading part of `source` whose lexical context is certain, comments blanked and string
/// contents replaced by `-`, unit for unit.
fn mask_certain_code(p: &mut Patterns, source: &[u16]) -> Result<Vec<u16>, JsError> {
    let is_terminator = |u: u16| matches!(u, 0x0a | 0x0d | 0x2028 | 0x2029);
    let blank = |out: &mut Vec<u16>, part: &[u16]| {
        out.extend(
            part.iter()
                .map(|&u| if is_terminator(u) { u } else { u16::from(b' ') }),
        );
    };
    let mut out = Vec::new();
    let mut at = 0;
    if source.starts_with(&[u16::from(b'#'), u16::from(b'!')]) {
        at = source
            .iter()
            .position(|&u| is_terminator(u))
            .unwrap_or(source.len());
        blank(&mut out, source.get(..at).unwrap_or_default());
    }
    while at < source.len() {
        p.certain_code.last_index = at;
        let Some(token) = p.certain_code.try_exec(source)? else {
            break;
        };
        if token.get(3).is_some() {
            break;
        }
        let part = token.as_slice(source);
        if token.get(1).is_some() {
            blank(&mut out, part);
        } else if token.get(2).is_some() {
            let quote = part.first().copied().unwrap_or_default();
            out.push(quote);
            out.extend(std::iter::repeat_n(
                u16::from(b'-'),
                part.len().saturating_sub(2),
            ));
            out.push(quote);
        } else {
            out.extend_from_slice(part);
        }
        at += part.len();
    }
    Ok(out)
}

/// `source` with its type-only statements (those in certain code) blanked out.
fn without_type_only_statements(p: &mut Patterns, source: &[u16]) -> Result<Vec<u16>, JsError> {
    let masked = mask_certain_code(p, source)?;
    let mut out = Vec::new();
    let mut kept = 0;
    for found in all_matches(&p.type_only, &masked)? {
        out.extend_from_slice(source.get(kept..found.index).unwrap_or_default());
        out.push(u16::from(b' '));
        kept = found.end;
    }
    out.extend_from_slice(source.get(kept..).unwrap_or_default());
    Ok(out)
}

/// `spelled` with its `\u` escapes decoded.
fn identifier_name(p: &Patterns, spelled: &[u16]) -> Result<Vec<u16>, JsError> {
    if !spelled.contains(&u16::from(b'\\')) {
        return Ok(spelled.to_vec());
    }
    let mut out = Vec::new();
    let mut kept = 0;
    for found in all_matches(&p.identifier_escape, spelled)? {
        let digits = found
            .group(spelled, 1)
            .or_else(|| found.group(spelled, 2))
            .map(text)
            .unwrap_or_default();
        out.extend_from_slice(spelled.get(kept..found.index).unwrap_or_default());
        // `parseInt` of hex digits: a long run is just a large number.
        let code_point = digits.chars().fold(0_u64, |n, c| {
            (n * 16 + u64::from(c.to_digit(16).unwrap_or(0))).min(u64::from(u32::MAX))
        });
        if code_point <= 0x10_ffff {
            let cp = code_point as u32;
            if cp > 0xffff {
                let v = cp - 0x10000;
                out.push(0xd800 + (v >> 10) as u16);
                out.push(0xdc00 + (v & 0x3ff) as u16);
            } else {
                out.push(cp as u16);
            }
        } else {
            out.extend_from_slice(found.as_slice(spelled));
        }
        kept = found.end;
    }
    out.extend_from_slice(spelled.get(kept..).unwrap_or_default());
    Ok(out)
}

/// The identifier that starts at `at`, escapes decoded (which can leave a lone surrogate), and
/// where it ends.
fn identifier_at(
    p: &mut Patterns,
    code: &[u16],
    at: usize,
) -> Result<Option<(Vec<u16>, usize)>, JsError> {
    let mut end = at;
    p.identifier_at.last_index = at;
    while let Some(found) = p.identifier_at.try_exec(code)? {
        end = found.end;
    }
    let spelled = code.get(at..end).filter(|s| !s.is_empty());
    let name = spelled.map(|s| identifier_name(p, s)).transpose()?;
    Ok(name.map(|name| (name, end)))
}

struct Literal {
    quote: u16,
    body: Vec<u16>,
    end: usize,
}

/// The string or template literal that starts at `at`, if one does.
fn literal_at(p: &mut Patterns, code: &[u16], at: usize) -> Result<Option<Literal>, JsError> {
    p.string_literal.last_index = at;
    let Some(found) = p.string_literal.try_exec(code)? else {
        return Ok(None);
    };
    let body = (1..=3)
        .find_map(|i| found.group(code, i))
        .unwrap_or_default()
        .to_vec();
    Ok(Some(Literal {
        quote: code.get(at).copied().unwrap_or_default(),
        body,
        end: found.end,
    }))
}

/// Passes what V8 lets stand between two tokens: whitespace and comments. Comment ends come
/// from a sorted index and every walk's end is remembered at each comment it passed.
#[derive(Default)]
struct Gaps {
    block_closes: Option<Vec<usize>>,
    line_ends: Option<Vec<usize>>,
    walked: HashMap<usize, usize>,
}

/// The first entry of ascending `sorted` that is at least `from`.
fn first_at_or_after(sorted: &[usize], from: usize) -> Option<usize> {
    sorted.get(sorted.partition_point(|&x| x < from)).copied()
}

fn starts_at(code: &[u16], at: usize, what: &str) -> bool {
    what.encode_utf16()
        .enumerate()
        .all(|(i, u)| code.get(at + i) == Some(&u))
}

impl Gaps {
    fn line_ends(&mut self, p: &Patterns, code: &[u16]) -> Result<&[usize], JsError> {
        if self.line_ends.is_none() {
            let found = all_matches(&p.line_terminator, code)?;
            self.line_ends = Some(found.iter().map(|m| m.index).collect());
        }
        Ok(self.line_ends.as_deref().unwrap_or_default())
    }

    /// Whether the gap holds a line terminator, after which ASI can end the statement.
    fn breaks_line(
        &mut self,
        p: &Patterns,
        code: &[u16],
        from: usize,
        to: usize,
    ) -> Result<bool, JsError> {
        let ends = self.line_ends(p, code)?;
        Ok(first_at_or_after(ends, from).is_some_and(|end| end < to))
    }

    fn skip(&mut self, p: &mut Patterns, code: &[u16], mut at: usize) -> Result<usize, JsError> {
        let mut passed = Vec::new();
        let mut end = None;
        let end = loop {
            if let Some(end) = end {
                break end;
            }
            p.whitespace.last_index = at;
            if p.whitespace.try_test(code)? {
                at = p.whitespace.last_index;
            }
            if starts_at(code, at, "/*") {
                if self.block_closes.is_none() {
                    let found = all_matches(&p.block_close, code)?;
                    self.block_closes = Some(found.iter().map(|m| m.index).collect());
                }
                let closes = self.block_closes.as_deref().unwrap_or_default();
                match first_at_or_after(closes, at + 2) {
                    // An unclosed comment is a syntax error, not a gap.
                    None => end = Some(at),
                    Some(close) => at = close + 2,
                }
            } else if starts_at(code, at, "//")
                || starts_at(code, at, "<!--")
                || starts_at(code, at, "-->")
            {
                at = first_at_or_after(self.line_ends(p, code)?, at).unwrap_or(code.len());
            } else {
                end = Some(at);
            }
            if end.is_none() {
                passed.push(at);
                end = self.walked.get(&at).copied();
            }
        };
        for position in passed {
            self.walked.insert(position, end);
        }
        Ok(end)
    }
}

/// Words that may follow an expression on the same line.
const EXPRESSION_WORDS: [&str; 6] = ["in", "instanceof", "of", "as", "satisfies", "implements"];
/// Functions that load the module named by their argument.
const LOADING_FUNCTIONS: [&str; 3] = ["import", "require", "getBuiltinModule"];
/// The properties code may read from the CommonJS `module` variable.
const MODULE_PROPERTIES: [&str; 2] = ["exports", "require"];
/// Comment pragmas that make tsx add an import to a JSX file.
const JSX_RUNTIME_PRAGMAS: [&str; 2] = ["jsxRuntime", "jsxImportSource"];

/// The findings, once each, in the order first met.
#[derive(Default)]
struct Found {
    seen: HashSet<Vec<u16>>,
    list: Vec<String>,
}

impl Found {
    fn add(&mut self, what: &[u16]) {
        if self.seen.insert(what.to_vec()) {
            self.list.push(text(what));
        }
    }
    fn say(&mut self, what: &str) {
        self.add(&units(what));
    }
    fn quoted(&mut self, before: &str, specifier: &[u16], after: &str) {
        let mut all = units(before);
        all.extend_from_slice(specifier);
        all.extend(after.encode_utf16());
        self.add(&all);
    }
}

/// The loading statements in `source` (the text of `file`) that leave the skill directory or
/// cannot be checked.
pub fn find_outside_imports(
    skill_root: &str,
    file: &str,
    source: &str,
    hashed: Option<&HashedSkillTree>,
) -> Result<Vec<String>, JsError> {
    let mut p = patterns()?;
    let code = without_type_only_statements(&mut p, &units(source))?;
    let mut gaps = Gaps::default();
    let mut found = Found::default();
    let check = |p: &Patterns, found: &mut Found, specifier: &[u16]| -> Result<(), JsError> {
        if leaves(p, skill_root, file, specifier, hashed)? {
            found.quoted("\"", specifier, "\"");
        }
        Ok(())
    };
    let mut identifiers: Vec<(usize, usize)> = Vec::new();
    for found in all_matches(&p.identifier, &code)? {
        match identifiers.last_mut() {
            Some((_, end)) if *end == found.index => *end = found.end,
            _ => identifiers.push((found.index, found.end)),
        }
    }
    for (start, end) in identifiers {
        let spelled = code.get(start..end).unwrap_or_default();
        let name = text(&identifier_name(&p, spelled)?);
        // The function as a finding names it.
        let mut called = units(&name);
        if name == "dlopen" {
            found.say("dlopen()");
        }
        if JSX_RUNTIME_PRAGMAS.contains(&name.as_str()) {
            found.say(&format!("@{name}"));
        }
        if name != "from" && name != "module" && !LOADING_FUNCTIONS.contains(&name.as_str()) {
            continue;
        }
        let mut at = gaps.skip(&mut p, &code, end)?;
        let unit = |at: usize| code.get(at).copied();
        if name == "module" {
            // `module.x`, `module?.x`, `module[…]`, `module?.[…]`.
            let member = if starts_at(&code, at, "?.") {
                gaps.skip(&mut p, &code, at + 2)?
            } else if unit(at) == Some(u16::from(b'.')) {
                gaps.skip(&mut p, &code, at + 1)?
            } else {
                at
            };
            let property = if member == at {
                None
            } else {
                identifier_at(&mut p, &code, member)?
            };
            match property {
                Some((property, _)) if !MODULE_PROPERTIES.contains(&text(&property).as_str()) => {
                    found.quoted("module.", &property, "");
                }
                None if unit(member) == Some(u16::from(b'[')) => found.say("module[…]"),
                _ => {}
            }
            continue;
        }
        if name == "from" || name == "import" {
            // `… from "x"` and side-effect `import "x"`.
            if let Some(literal) = literal_at(&mut p, &code, at)?
                && literal.quote != u16::from(b'`')
            {
                check(&p, &mut found, &literal.body)?;
            }
            if name == "from" {
                continue;
            }
            // `import.meta` is data; `import.source(…)` and `import.defer(…)` load.
            if unit(at) == Some(u16::from(b'.')) {
                let after_dot = gaps.skip(&mut p, &code, at + 1)?;
                let Some((phase, phase_end)) = identifier_at(&mut p, &code, after_dot)? else {
                    continue;
                };
                if text(&phase) == "meta" {
                    continue;
                }
                called = units("import.");
                called.extend_from_slice(&phase);
                at = gaps.skip(&mut p, &code, phase_end)?;
            }
        } else if let Some((word, _)) = identifier_at(&mut p, &code, at)?
            && !EXPRESSION_WORDS.contains(&text(&word).as_str())
            && !gaps.breaks_line(&p, &code, end, at)?
        {
            continue;
        }
        if starts_at(&code, at, "?.") {
            at = gaps.skip(&mut p, &code, at + 2)?;
        }
        if unit(at) != Some(u16::from(b'(')) {
            // `import` also opens a declaration, checked above.
            if name != "import" {
                found.quoted("", &called, " used other than as a direct call");
            }
            continue;
        }
        let inside = gaps.skip(&mut p, &code, at + 1)?;
        let argument = literal_at(&mut p, &code, inside)?;
        let after = match &argument {
            Some(argument) => {
                let next = gaps.skip(&mut p, &code, argument.end)?;
                unit(next)
            }
            None => None,
        };
        let closes = matches!(after, Some(u) if u == u16::from(b',') || u == u16::from(b')'));
        match argument {
            Some(argument)
                if closes
                    && !(argument.quote == u16::from(b'`')
                        && argument
                            .body
                            .windows(2)
                            .any(|w| w == [u16::from(b'$'), u16::from(b'{')])) =>
            {
                check(&p, &mut found, &argument.body)?;
            }
            _ => found.quoted("", &called, "() with a computed specifier"),
        }
    }
    Ok(found.list)
}

/// The `main` entries of a package.json under the skill that resolve outside it, to a file the
/// scan does not read or (given `hashed`) to nothing in it. Every key spelled `main` is
/// checked, at any depth.
pub fn find_outside_package_targets(
    skill_root: &str,
    file: &str,
    source: &str,
    hashed: Option<&HashedSkillTree>,
) -> Result<Vec<String>, JsError> {
    let p = patterns()?;
    let content = source.strip_prefix('\u{feff}').unwrap_or(source);
    if parse(content).is_err() {
        return Ok(vec![
            "package.json does not parse, so its main cannot be checked".to_owned(),
        ]);
    }
    let code = units(content);
    let mut found = Found::default();
    let mut key: Option<Vec<u16>> = None;
    let mut value_of: Option<Vec<u16>> = None;
    let quote = u16::from(b'"');
    for matched in all_matches(&p.json_token, &code)? {
        let token = matched.as_slice(&code);
        let is_string = token.first() == Some(&quote);
        if let Some(of) = value_of.take() {
            if is_string && unquoted_key_is_main(&of)? {
                let main = token.get(1..token.len() - 1).unwrap_or_default().to_vec();
                // A bare `main` is a path relative to the package.
                let specifier = if p.relative_specifier.clone().try_test(&main)? {
                    main.clone()
                } else {
                    let mut with = units("./");
                    with.extend_from_slice(&main);
                    with
                };
                if path::is_absolute(&text(&main))
                    || main.contains(&u16::from(b':'))
                    || leaves(&p, skill_root, file, &specifier, hashed)?
                {
                    found.quoted("main \"", &main, "\"");
                }
            }
            key = None;
        } else if token == [u16::from(b':')] && key.is_some() {
            value_of = key.clone();
        } else {
            key = is_string.then(|| token.to_vec());
        }
    }
    Ok(found.list)
}

/// `valueOf === '"main"' || JSON.parse(valueOf) === "main"`.
fn unquoted_key_is_main(token: &[u16]) -> Result<bool, JsError> {
    if text(token) == "\"main\"" {
        return Ok(true);
    }
    let key = sb_js::json::parse_js(&sb_js::JsString::from_units(token.to_vec()))?;
    Ok(key
        .as_str()
        .is_some_and(|s| s.units() == units("main").as_slice()))
}
