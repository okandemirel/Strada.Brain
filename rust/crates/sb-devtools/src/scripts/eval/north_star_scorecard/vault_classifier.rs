//! The vault indexes: what each indexed file is, and what retrieval could return.

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::csharp_census::{framework_kind, report_path};
use super::db_readers::Learning;
use super::js::{ScoreError, bump, exec, js, number, regex, template, units};
use super::sqlite_ro::{count_of, exists, has_table, open_read_only, resolve, unreadable};
use super::unity_readers::FrameworkDirs;

fn upstream_name(kind: &str) -> &'static str {
    match kind {
        "core" => "Strada.Core",
        "modules" => "Strada.Modules",
        _ => "Strada.MCP",
    }
}

fn test(source: &str, flags: &str, text: &str) -> Result<bool, ScoreError> {
    Ok(exec(&mut regex(source, flags)?, &units(text))?.is_some())
}

/// `classifyVaultPath`: what one indexed file is, judged from its absolute path.
pub fn classify_vault_path(abs_path: &str, upstream: Option<&str>) -> Result<String, ScoreError> {
    let path = report_path(abs_path);
    let parts: Vec<&str> = path.split('/').collect();
    let mut found = None;
    for i in (0..parts.len().saturating_sub(1)).rev() {
        if let Some(kind) = framework_kind(parts.get(i).copied().unwrap_or_default())? {
            found = Some((i, kind));
            break;
        }
    }
    let Some((at, kind)) = found else {
        if test(r"\.cs$", "i", abs_path)? && parts.contains(&"Assets") {
            return Ok("game-code".to_owned());
        }
        return Ok(if test(r"\.md$", "i", abs_path)? {
            "project-note"
        } else {
            "project-other"
        }
        .to_owned());
    };
    let inner = parts.get(at + 1..).unwrap_or_default();
    if inner.first() == Some(&"Documentation~") {
        return Ok(format!("{kind}:docs"));
    }
    if test(r"\.(cs|ts|mts|js|mjs)$", "i", abs_path)?
        && !inner.contains(&"node_modules")
        && !inner.contains(&"dist")
    {
        return Ok(format!("{kind}:source"));
    }
    if test(r"\.(md|txt)$", "i", abs_path)? {
        let readme = r"^(README|CHANGELOG|LICENSE|CONTRIBUTING|SECURITY)\b";
        if let [only] = inner
            && test(readme, "i", only)?
        {
            return Ok(format!("{kind}:readme"));
        }
        // A vendored copy is plain files in the game's repo, so only the upstream checkout can
        // say whether a note came with the framework.
        let Some(upstream) = upstream.filter(|u| !u.is_empty()) else {
            return Ok(format!("{kind}:note-unverified"));
        };
        let mut joined = vec![upstream, upstream_name(&kind)];
        joined.extend_from_slice(inner);
        let there = exists(&sb_js::path::join(&joined));
        let class = if there { "upstream-doc" } else { "leaked-note" };
        return Ok(format!("{kind}:{class}"));
    }
    Ok(format!("{kind}:other"))
}

/// Named vaults always, found ones only when they exist.
#[must_use]
pub fn discover_vaults(
    project: Option<&str>,
    explicit: &[String],
    dirs: &FrameworkDirs,
) -> Vec<String> {
    let mut found = Vec::new();
    if let Some(project) = project.filter(|p| !p.is_empty()) {
        for dir in std::iter::once(project).chain(dirs.all().map(String::as_str)) {
            found.push(sb_js::path::join(&[dir, ".strada", "vault", "index.db"]));
        }
    }
    let mut out: Vec<String> = Vec::new();
    for path in explicit
        .iter()
        .cloned()
        .chain(found.into_iter().filter(|p| exists(p)))
    {
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct Index {
    pub files: usize,
    pub counts: Object,
    /// Absolute path and class, in the order first seen.
    pub classes: Vec<(String, String)>,
    pub embeddings: f64,
    pub mode: Value,
}

#[derive(Clone, Debug)]
pub struct Vault {
    pub path: String,
    pub read: Result<Index, String>,
}

/// `The "paths[1]" argument must be of type string`, of a column that holds none.
fn not_a_string(argument: &str, value: &Value) -> Result<ScoreError, ScoreError> {
    let received = match value {
        Value::Number(n) if *n == 0.0 && n.is_sign_negative() => "type number (-0)".to_owned(),
        Value::Number(_) => format!("type number ({})", template(value)?.to_string_lossy()),
        Value::Object(_) => "an instance of Buffer".to_owned(),
        other => template(other)?.to_string_lossy(),
    };
    Ok(ScoreError::thrown(
        "TypeError [ERR_INVALID_ARG_TYPE]",
        format!("The \"{argument}\" argument must be of type string. Received {received}"),
    ))
}

/// A column handed to `path.resolve`, which takes a string only.
pub fn path_argument<'a>(argument: &str, value: &'a Value) -> Result<&'a JsString, ScoreError> {
    match value {
        Value::String(s) => Ok(s),
        other => Err(not_a_string(argument, other)?),
    }
}

fn read_index(
    db: &sb_sqlite::Connection,
    root: &str,
    upstream: Option<&str>,
) -> Result<Index, ScoreError> {
    let mut counts = Object::new();
    let mut classes: Vec<(String, String)> = Vec::new();
    let mut seen = std::collections::HashMap::new();
    for r in sb_sqlite::all(db, "SELECT path FROM vault_files", &[])? {
        let path = r.get("path").cloned().unwrap_or(Value::Undefined);
        let path = path_argument("paths[1]", &path)?.to_string_lossy();
        let abs = sb_js::path::resolve(&[root, &path], super::sqlite_ro::cwd);
        let class = classify_vault_path(&abs, upstream)?;
        bump(&mut counts, &js![class])?;
        match seen.get(&abs) {
            Some(&i) => {
                if let Some(entry) = classes.get_mut::<usize>(i) {
                    entry.1 = class;
                }
            }
            None => {
                seen.insert(abs.clone(), classes.len());
                classes.push((abs, class));
            }
        }
    }
    let embeddings = if has_table(db, "vault_embeddings")? {
        count_of(db, "SELECT count(*) FROM vault_embeddings", &[])?
    } else {
        0.0
    };
    let mode = if has_table(db, "vault_meta")? {
        let sql = "SELECT value FROM vault_meta WHERE key = 'embedding_mode'";
        sb_sqlite::get(db, sql, &[])?
            .and_then(|r| r.get("value").cloned())
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Ok(Index {
        files: classes.len(),
        counts,
        classes,
        embeddings,
        mode,
    })
}

#[must_use]
pub fn read_vault(path: &str, upstream: Option<&str>) -> Vault {
    let src = open_read_only("vault index", path);
    let Some(db) = &src.db else {
        return Vault {
            path: path.to_owned(),
            read: Err(src.cause_text().to_owned()),
        };
    };
    let shown = src.shown_path().to_owned();
    // The index lives at <root>/.strada/vault/index.db; its paths are relative to <root>.
    let root = sb_js::path::dirname(&sb_js::path::dirname(&sb_js::path::dirname(&shown)));
    let read = (|| {
        if !has_table(db, "vault_files")? {
            return Ok(Err(format!("{path} has no vault_files table")));
        }
        Ok::<_, ScoreError>(Ok(read_index(db, &resolve(&root), upstream)?))
    })();
    match read {
        Ok(Ok(index)) => Vault {
            path: shown,
            read: Ok(index),
        },
        Ok(Err(cause)) => Vault {
            path: path.to_owned(),
            read: Err(cause),
        },
        Err(error) => Vault {
            read: Err(unreadable(&src, &error)),
            path: shown,
        },
    }
}

/// What the retrievals of `learning.db` came to, and which half was empty.
pub fn retrieval_line(l: &Learning) -> Result<JsString, ScoreError> {
    let of = |o: &Object, key: &str| o.get(key).cloned().unwrap_or(Value::Undefined);
    let n = of(&l.retrievals, "n");
    let raw = js![
        template(&of(&l.retrievals, "anything"))?,
        " of ",
        template(&n)?,
        " retrievals returned anything"
    ];
    let rolled_n = of(&l.rollup, "n");
    let rolled = if number(&rolled_n)? > 0.0 {
        js![
            "; ",
            template(&rolled_n)?,
            " older retrievals rolled up with ",
            template(&of(&l.rollup, "insights"))?,
            " insights returned in total"
        ]
    } else {
        js![""]
    };
    // WHICH HALF WAS EMPTY: the scope held no learning, or it held learning that did not match.
    let loaded = of(&l.retrievals, "loaded");
    let loaded = if matches!(n, Value::Number(n) if n == 0.0) {
        js![""]
    } else if matches!(loaded, Value::Null) {
        js![
            "; the rows predate the candidate count, so an empty scope cannot be told from an unmatched one"
        ]
    } else if matches!(loaded, Value::Number(n) if n == 0.0) {
        js!["; no candidate was ever loaded (the scope held no learning to match against)"]
    } else {
        js![
            "; ",
            template(&loaded)?,
            " candidates were loaded across them"
        ]
    };
    Ok(js![raw, rolled, loaded])
}
