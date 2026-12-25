//! What a module already holds, read before the tool writes anything.

use std::future::ready;

use sb_contracts::AppError;
use sb_js::dir::{Kind, read_dir_recursive};
use sb_js::json::{self, Value};
use sb_js::{JsString, Regex, cmp16, path};

use super::super::input::thrown;

#[derive(Clone)]
pub(super) struct Assembly {
    pub(super) rel: String,
    /// `None` when unreadable, or when it declares no name.
    pub(super) name: Option<JsString>,
}

#[derive(Clone)]
pub(super) struct ModuleSources {
    /// Every file, module-relative with `/` separators, sorted.
    pub(super) files: Vec<String>,
    /// C# sources by module-relative path, comments stripped.
    csharp: Vec<(String, String)>,
    pub(super) assemblies: Vec<Assembly>,
}

pub(super) fn ends_with_ignoring_case(name: &str, suffix: &str) -> bool {
    // The suffixes are ASCII, and nothing else folds to their letters.
    let (name, suffix) = (name.as_bytes(), suffix.as_bytes());
    name.len()
        .checked_sub(suffix.len())
        .and_then(|at| name.get(at..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

/// `readFile(file, "utf-8").catch(() => "")`.
async fn read(module_root: &str, rel: &str) -> String {
    let mut parts = vec![module_root];
    parts.extend(rel.split('/'));
    let bytes = ready(std::fs::read(path::join(&parts))).await;
    bytes.map_or_else(
        |_| String::new(),
        |b| String::from_utf8_lossy(&b).into_owned(),
    )
}

pub(super) async fn read_module_sources(module_root: String) -> Result<ModuleSources, AppError> {
    let entries = ready(read_dir_recursive(&module_root))
        .await
        .unwrap_or_default();
    let mut files: Vec<String> = entries
        .iter()
        .filter(|found| found.entry.kind == Kind::File)
        .map(|found| {
            found
                .relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect();
    files.sort_by(|a, b| cmp16(a, b));
    let mut block = Regex::new(r"\/\*[\s\S]*?\*\/", "g").map_err(thrown)?;
    let mut line = Regex::new(r"\/\/.*$", "gm").map_err(thrown)?;
    let mut csharp = Vec::new();
    let mut assemblies = Vec::new();
    for rel in &files {
        if ends_with_ignoring_case(rel, ".cs") {
            let source = read(&module_root, rel).await;
            let source = block.replace(&source, "").map_err(thrown)?;
            csharp.push((rel.clone(), line.replace(&source, "").map_err(thrown)?));
        } else if ends_with_ignoring_case(rel, ".asmdef") {
            // An unreadable .asmdef still owns its folder.
            let name = json::parse(&read(&module_root, rel).await)
                .ok()
                .and_then(|parsed| match parsed.get("name") {
                    Some(Value::String(name)) => Some(name.clone()),
                    _ => None,
                });
            assemblies.push(Assembly {
                rel: rel.clone(),
                name,
            });
        }
    }
    Ok(ModuleSources {
        files,
        csharp,
        assemblies,
    })
}

/// The module file that already declares `type`: one named for it, or any C# source declaring
/// it.
pub(super) fn declaration_of<'a>(
    module: &'a ModuleSources,
    type_name: &str,
) -> Result<Option<&'a str>, AppError> {
    let file = format!("{type_name}.cs");
    let under = format!("/{file}");
    if let Some(named) = module
        .files
        .iter()
        .find(|rel| **rel == file || rel.ends_with(&under))
    {
        return Ok(Some(named));
    }
    let source = format!(r"\b(?:class|interface|struct|record|enum)\s+{type_name}\b");
    let mut declares = Regex::new(&source, "").map_err(thrown)?;
    for (rel, text) in &module.csharp {
        if declares.test(text).map_err(thrown)? {
            return Ok(Some(rel));
        }
    }
    Ok(None)
}

/// The module-relative folder of a module-relative file; `""` for the module root.
pub(super) fn folder_of(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The type a generated source declares.
pub(super) fn declared_type(source: &str) -> Result<Option<String>, AppError> {
    let mut comments = Regex::new(r"\/\/.*$", "gm").map_err(thrown)?;
    let source = comments.replace(source, "").map_err(thrown)?;
    let mut declares =
        Regex::new(r"\b(?:class|interface|struct|record|enum)\s+(\w+)", "").map_err(thrown)?;
    let found = declares.exec(&source).map_err(thrown)?;
    Ok(found.and_then(|m| m.groups.get(1).cloned().flatten()))
}
