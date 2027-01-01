//! `scripts/memory-index.mjs`: derives `docs/memory/CORE.md` and `INDEX.md` from the entries.

use std::fs;

use sb_js::json::{Object, Value};
use sb_js::{Captures, DepthGuard, JsString, Regex, cmp16, index_of16, locale_compare, path};

use crate::scripts::support::{exists, fs_error, read_text, thrown, uncaught};

pub const CORE_LINE_LIMIT: usize = 40;
const KINDS: [&str; 4] = ["decision", "guideline", "gotcha", "spike"];
const REQUIRED: [&str; 9] = [
    "id",
    "kind",
    "tier",
    "status",
    "topics",
    "paths",
    "purpose",
    "summary",
    "decided_on",
];
const SECTIONS: [&str; 4] = [
    "## Context",
    "## Decision",
    "## Rejected alternatives",
    "## Consequences",
];
const BANNER: &str = "<!-- DERIVED from docs/memory/entries by `node scripts/memory-index.mjs`. Do not edit or hand-merge: regenerate. -->";

/// The frontmatter object: its own keys, and what a `__proto__` line put behind them.
#[derive(Clone, Debug, Default)]
pub struct Fields {
    own: Object,
    proto: Option<Value>,
}

impl Fields {
    fn set(&mut self, key: &str, value: Value) {
        if key != "__proto__" {
            self.own.insert(key, value);
        } else if matches!(self.proto, Some(Value::Null))
            || self
                .proto
                .as_ref()
                .is_some_and(|p| p.as_object().is_some_and(|o| o.get("__proto__").is_some()))
        {
            // Without a prototype, or with one that has a `__proto__` of its own, the name is a
            // key like any other, and none reads it.
        } else if matches!(value, Value::Object(_) | Value::Array(_) | Value::Null) {
            self.proto = Some(value);
        }
    }

    /// `fields[key]`.
    #[must_use]
    pub fn get(&self, key: &str) -> &Value {
        static UNDEFINED: Value = Value::Undefined;
        self.own
            .get(key)
            .or_else(|| self.proto.as_ref()?.as_object()?.get(key))
            .unwrap_or(&UNDEFINED)
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub file: String,
    pub fields: Fields,
    pub body: String,
    pub problems: Vec<JsString>,
}

fn regex(source: &str, flags: &str) -> Result<Regex, String> {
    Regex::new(source, flags).map_err(|e| thrown(&e))
}

fn group_of(captures: &Captures, i: usize) -> String {
    captures
        .groups
        .get(i)
        .cloned()
        .flatten()
        .unwrap_or_default()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null | Value::Bool(false) => false,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// `` `${value}` ``.
fn text_of(value: &Value) -> Result<JsString, String> {
    Ok(match value {
        Value::String(s) => s.clone(),
        other => sb_js::template_string(other, &mut DepthGuard::new(512))
            .map_err(|e| thrown(&e))?
            .into(),
    })
}

fn joined(parts: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

macro_rules! line {
    ($($part:expr),+ $(,)?) => {{
        let mut out = JsString::new();
        $(out.push(&JsString::from($part));)+
        out
    }};
}

/// Primitives are equal by value; no two objects of different lines are the same one.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        _ => false,
    }
}

/// `(value ?? []).includes(needle)`; `shown` is how the error names the receiver.
fn includes(value: &Value, needle: &Value, shown: &str) -> Result<bool, String> {
    match value {
        Value::Undefined | Value::Null => Ok(false),
        Value::Array(items) => Ok(items.iter().any(|item| same(item, needle))),
        Value::String(s) => {
            Ok(index_of16(&s.to_string_lossy(), &text_of(needle)?.to_string_lossy(), 0).is_some())
        }
        _ => Err(format!(
            "TypeError: ({shown} ?? []).includes is not a function"
        )),
    }
}

fn scalar(raw: &str) -> Result<Option<Value>, String> {
    let v = sb_js::trim(raw);
    if v.is_empty() {
        return Ok(Some(Value::String(JsString::new())));
    }
    let structured = regex(r#"^[\[{"]"#, "")?.test(v).map_err(|e| thrown(&e))?
        || regex(r"^(null|true|false|-?\d+(\.\d+)?)$", "")?
            .test(v)
            .map_err(|e| thrown(&e))?;
    if structured {
        return Ok(sb_js::json::parse(v).ok());
    }
    Ok(Some(Value::String(v.into())))
}

/// One entry file: frontmatter fields, the body, and the file name.
///
/// # Errors
///
/// What the regular expressions throw on a huge file.
pub fn parse_entry(text: &str, file: &str) -> Result<Entry, String> {
    let normal = text.replace("\r\n", "\n");
    let normal = JsString::from(normal.as_str());
    let front = regex(r"^---\n([\s\S]*?)\n---\n([\s\S]*)$", "")?
        .exec_js(&normal)
        .map_err(|e| thrown(&e))?;
    let Some(m) = front else {
        return Ok(Entry {
            file: file.to_owned(),
            fields: Fields::default(),
            body: text.to_owned(),
            problems: vec![line!(file, ": no frontmatter")],
        });
    };
    let mut fields = Fields::default();
    let mut problems = Vec::new();
    let mut key_value = regex(r"^([a-z_]+):\s?(.*)$", "")?;
    for row in group_of(&m, 1).split('\n') {
        if sb_js::trim(row).is_empty() {
            continue;
        }
        let Some(kv) = key_value.exec(row).map_err(|e| thrown(&e))? else {
            problems.push(line!(file, ": unreadable frontmatter line \"", row, "\""));
            continue;
        };
        let key = group_of(&kv, 1);
        match scalar(&group_of(&kv, 2))? {
            Some(value) => fields.set(&key, value),
            None => problems.push(line!(file, ": ", key.as_str(), " is not valid JSON")),
        }
    }
    Ok(Entry {
        file: file.to_owned(),
        fields,
        body: group_of(&m, 2),
        problems,
    })
}

/// Topic ids registered in `topics.yaml`.
///
/// # Errors
///
/// What the regular expression throws on a huge file.
pub fn parse_topics(text: &str) -> Result<Vec<String>, String> {
    let found = regex(r"^\s*-\s*id:\s*([\w-]+)", "gm")?
        .match_all(text)
        .map_err(|e| thrown(&e))?;
    Ok(found.iter().map(|m| group_of(m, 1)).collect())
}

/// Every reason the set of entries is not acceptable, as sentences.
///
/// # Errors
///
/// What the script throws on a value of a kind it did not expect.
pub fn validate(entries: &[Entry], topics: &[String]) -> Result<Vec<JsString>, String> {
    let mut problems: Vec<JsString> = entries.iter().flat_map(|e| e.problems.clone()).collect();
    // A `Map` keeps the last of two entries with one id.
    let by_id = |id: &Value| entries.iter().rev().find(|e| same(e.fields.get("id"), id));
    let mut rejected_section = regex(r"## Rejected alternatives\n([\s\S]*?)(?:\n## |$)", "")?;
    for e in entries {
        let f = &e.fields;
        let file = e.file.as_str();
        for key in REQUIRED {
            let value = f.get(key);
            if matches!(value, Value::Undefined)
                || matches!(value, Value::String(s) if s.is_empty())
            {
                problems.push(line!(file, ": missing ", key));
            }
        }
        let id = f.get("id");
        if truthy(id) {
            let tail = line!("-", &text_of(id)?, ".md");
            if !JsString::from(file).units().ends_with(tail.units()) {
                problems.push(line!(file, ": file name must end with ", &tail));
            }
        }
        let decided = f.get("decided_on");
        if truthy(decided)
            && !JsString::from(file)
                .units()
                .starts_with(text_of(decided)?.units())
        {
            problems.push(line!(file, ": file name must start with decided_on"));
        }
        let kind = f.get("kind");
        if truthy(kind) && !matches!(kind, Value::String(s) if KINDS.iter().any(|k| s == k)) {
            problems.push(line!(
                file,
                ": kind ",
                &text_of(kind)?,
                " is not one of ",
                KINDS.join(", ").as_str(),
            ));
        }
        let tier = f.get("tier").as_number();
        if tier != Some(0.0) && tier != Some(1.0) {
            problems.push(line!(file, ": tier must be 0 or 1"));
        }
        if tier == Some(0.0) && !truthy(f.get("tier_reason")) {
            problems.push(line!(file, ": tier 0 needs a tier_reason"));
        }
        for t in f.get("topics").as_array().unwrap_or_default() {
            if !matches!(t, Value::String(s) if topics.iter().any(|known| s == known.as_str())) {
                problems.push(line!(
                    file,
                    ": topic ",
                    &text_of(t)?,
                    " is not in topics.yaml"
                ));
            }
        }
        for s in SECTIONS {
            if !e.body.contains(s) {
                problems.push(line!(file, ": missing section \"", s, "\""));
            }
        }
        let rejected = rejected_section
            .exec(&e.body)
            .map_err(|e| thrown(&e))?
            .map(|m| sb_js::trim(&group_of(&m, 1)).to_owned())
            .unwrap_or_default();
        if e.body.contains("## Rejected alternatives") && sb_js::len16(&rejected) < 20 {
            problems.push(line!(
                file,
                ": Rejected alternatives is empty — list what was rejected, or say why nothing was",
            ));
        }
        for other in f.get("conflicts_with").as_array().unwrap_or_default() {
            match by_id(other) {
                None => problems.push(line!(
                    file,
                    ": conflicts_with ",
                    &text_of(other)?,
                    ", which does not exist",
                )),
                Some(o) => {
                    let theirs = o.fields.get("conflicts_with");
                    if !includes(theirs, id, "o.fields.conflicts_with")? {
                        problems.push(line!(
                            file,
                            ": conflict with ",
                            &text_of(other)?,
                            " is not recorded on both sides",
                        ));
                    }
                }
            }
        }
        let successor = f.get("superseded_by");
        if truthy(successor) && by_id(successor).is_none() {
            problems.push(line!(
                file,
                ": superseded_by ",
                &text_of(successor)?,
                ", which does not exist",
            ));
        }
        if matches!(f.get("status"), Value::String(s) if s == "superseded") && !truthy(successor) {
            problems.push(line!(file, ": superseded but names no successor"));
        }
    }
    Ok(problems)
}

fn is_active(e: &Entry) -> bool {
    matches!(e.fields.get("status"), Value::String(s) if s == "active")
}

/// The entries in the order of `byDate`.
fn by_date(mut entries: Vec<&Entry>) -> Result<Vec<&Entry>, String> {
    // A sort of one entry asks for no date.
    if entries.len() < 2 {
        return Ok(entries);
    }
    let mut dated = Vec::new();
    for e in entries.drain(..) {
        dated.push((text_of(e.fields.get("decided_on"))?.to_string_lossy(), e));
    }
    dated.sort_by(|a, b| {
        locale_compare(&a.0, &b.0).then_with(|| locale_compare(&a.1.file, &b.1.file))
    });
    Ok(dated.into_iter().map(|(_, e)| e).collect())
}

fn page(lines: &[JsString]) -> JsString {
    let mut out = joined(lines, "\n");
    out.push_str("\n");
    out
}

/// `CORE.md`.
///
/// # Errors
///
/// As [`validate`].
pub fn build_core(entries: &[Entry]) -> Result<JsString, String> {
    let mut lines: Vec<JsString> = [
        BANNER,
        "# Team memory — core",
        "",
        "Read this at the start of every session. Tier-0 entries only, 40 lines at most. Open the entry for the why; `INDEX.md` lists the rest.",
        "",
    ]
    .map(JsString::from)
    .into();
    let core = entries
        .iter()
        .filter(|e| is_active(e) && e.fields.get("tier").as_number() == Some(0.0))
        .collect();
    for e in by_date(core)? {
        lines.push(line!(
            "- **",
            &text_of(e.fields.get("summary"))?,
            "** ",
            &text_of(e.fields.get("purpose"))?,
            " → `entries/",
            e.file.as_str(),
            "`",
        ));
    }
    Ok(page(&lines))
}

/// `(e.fields.paths ?? []).join(", ")`.
fn paths_of(value: &Value) -> Result<JsString, String> {
    match value {
        Value::Undefined | Value::Null => Ok(JsString::new()),
        Value::Array(items) => {
            let parts = items
                .iter()
                .map(|item| match item {
                    Value::Undefined | Value::Null => Ok(JsString::new()),
                    other => text_of(other),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(joined(&parts, ", "))
        }
        _ => Err("TypeError: (e.fields.paths ?? []).join is not a function".to_owned()),
    }
}

/// `INDEX.md`.
///
/// # Errors
///
/// As [`validate`].
pub fn build_index(entries: &[Entry], topics: &[String]) -> Result<JsString, String> {
    let mut lines: Vec<JsString> = [
        BANNER,
        "# Team memory — index",
        "",
        "Scan the topic you are about to work in, and open only the entries that match. Policy: `POLICY.md`.",
    ]
    .map(JsString::from)
    .into();
    for topic in topics {
        let asked = Value::String(topic.as_str().into());
        let mut rows = Vec::new();
        for e in entries.iter().filter(|e| is_active(e)) {
            if includes(e.fields.get("topics"), &asked, "e.fields.topics")? {
                rows.push(e);
            }
        }
        if rows.is_empty() {
            continue;
        }
        lines.push(JsString::new());
        lines.push(line!("## ", topic.as_str()));
        lines.push(JsString::new());
        for e in by_date(rows)? {
            let tier = if e.fields.get("tier").as_number() == Some(0.0) {
                " (core)"
            } else {
                ""
            };
            lines.push(line!(
                "- [",
                &text_of(e.fields.get("kind"))?,
                "]",
                tier,
                " ",
                &text_of(e.fields.get("summary"))?,
                " — `entries/",
                e.file.as_str(),
                "` · ",
                &paths_of(e.fields.get("paths"))?,
            ));
        }
    }
    Ok(page(&lines))
}

/// The entries and the topics of a memory directory.
///
/// # Errors
///
/// The message of the failed file system call.
pub fn load_memory(memory_dir: &str) -> Result<(Vec<Entry>, Vec<String>), String> {
    let entries_dir = path::join(&[memory_dir, "entries"]);
    let mut files = Vec::new();
    if exists(&entries_dir) {
        let listed = fs::read_dir(&entries_dir)
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(|e| {
                // libuv says ENOTDIR of a file, where Windows' listing calls it a bad name.
                let e = if cfg!(windows) && std::path::Path::new(&entries_dir).is_file() {
                    sb_log::node_fs::node_error("ENOTDIR")
                } else {
                    e
                };
                fs_error(&e, "scandir", &entries_dir)
            })?;
        files = listed
            .iter()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".md"))
            .collect();
    }
    files.sort_by(|a, b| cmp16(a, b));
    let mut entries = Vec::new();
    for file in &files {
        let text = read_text(&path::join(&[&entries_dir, file]))?;
        entries.push(parse_entry(&text, file)?);
    }
    let topics = parse_topics(&read_text(&path::join(&[memory_dir, "topics.yaml"]))?)?;
    Ok((entries, topics))
}

pub struct Derived {
    pub problems: Vec<JsString>,
    pub core: JsString,
    pub index: JsString,
}

/// Problems, plus the two derived files as they should read.
///
/// # Errors
///
/// What the script would have thrown.
pub fn derive(memory_dir: &str) -> Result<Derived, String> {
    let (entries, topics) = load_memory(memory_dir)?;
    let core = build_core(&entries)?;
    let mut problems = validate(&entries, &topics)?;
    let text = core.to_string_lossy();
    let core_lines = sb_js::trim_end(&text).split('\n').count();
    if core_lines > CORE_LINE_LIMIT {
        problems.push(line!(
            format!("CORE.md would be {core_lines} lines; the limit is {CORE_LINE_LIMIT} — move an entry to tier 1")
                .as_str()
        ));
    }
    let index = build_index(&entries, &topics)?;
    Ok(Derived {
        problems,
        core,
        index,
    })
}

/// The command line; `root` is the checkout whose `docs/memory` is read.
pub fn main(
    argv: &[String],
    root: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    match run(argv, root, out, err) {
        Ok(code) => code,
        Err(message) => {
            err(&uncaught(&message));
            1
        }
    }
}

fn run(
    argv: &[String],
    root: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> Result<u8, String> {
    let memory_dir = path::join(&[root, "docs", "memory"]);
    let Derived {
        problems,
        core,
        index,
    } = derive(&memory_dir)?;
    let core_path = path::join(&[&memory_dir, "CORE.md"]);
    let index_path = path::join(&[&memory_dir, "INDEX.md"]);
    let mut say = |problem: &JsString| {
        err(&format!("memory-index: {}", problem.to_string_lossy()));
    };
    if argv.iter().any(|a| a == "--check") {
        let mut stale = Vec::new();
        for (file, want) in [(&core_path, &core), (&index_path, &index)] {
            if !exists(file)
                || !read_text(file)?
                    .encode_utf16()
                    .eq(want.units().iter().copied())
            {
                stale.push(line!(
                    file.as_str(),
                    " is stale — run node scripts/memory-index.mjs"
                ));
            }
        }
        for p in problems.iter().chain(&stale) {
            say(p);
        }
        return Ok(u8::from(problems.len() + stale.len() != 0));
    }
    if !problems.is_empty() {
        for p in &problems {
            say(p);
        }
        return Ok(1);
    }
    for (file, text) in [(&core_path, &core), (&index_path, &index)] {
        fs::write(file, text.to_string_lossy()).map_err(|e| fs_error(&e, "open", file))?;
    }
    out("memory-index: wrote CORE.md and INDEX.md");
    Ok(0)
}
