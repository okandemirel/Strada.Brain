//! What the ported test files of the file tools share: a temporary folder and one call of a tool.

// Test code may unwrap, and not every test file uses every helper.
#![allow(clippy::unwrap_used, dead_code)]

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::{JsString, path};

/// A new folder under the temporary one, spelled as the file system spells it, removed on drop.
pub struct TempDir(pub String);

impl TempDir {
    pub fn new(prefix: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "{prefix}{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(
            sb_log::node_fs::canonicalize(dir)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned(),
        )
    }

    pub fn join(&self, parts: &[&str]) -> String {
        join(&self.0, parts)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Node's `join`.
pub fn join(base: &str, parts: &[&str]) -> String {
    let mut all = vec![base];
    all.extend_from_slice(parts);
    path::join(&all)
}

/// Writes `body` to `at`, making the folders above it.
pub fn write(at: &str, body: &str) {
    fs::create_dir_all(path::dirname(at)).unwrap();
    fs::write(at, body).unwrap();
}

pub fn read(at: &str) -> String {
    fs::read_to_string(at).unwrap()
}

pub fn mkdir(at: &str) {
    fs::create_dir_all(at).unwrap();
}

pub fn exists(at: &str) -> bool {
    Path::new(at).exists()
}

pub fn text(s: &str) -> Value {
    Value::String(JsString::from(s))
}

pub fn input(members: &[(&str, Value)]) -> Object {
    let mut object = Object::new();
    for (name, value) in members {
        object.insert(*name, value.clone());
    }
    object
}

pub fn context(project: &str) -> ToolContext {
    ToolContext {
        project_path: project.to_owned(),
        working_directory: project.to_owned(),
        ..ToolContext::default()
    }
}

pub fn read_only(project: &str) -> ToolContext {
    ToolContext {
        read_only: true,
        ..context(project)
    }
}

pub async fn call(
    tool: &dyn ITool,
    members: &[(&str, Value)],
    ctx: &ToolContext,
) -> ToolExecutionResult {
    tool.execute(input(members), ctx.clone()).await.unwrap()
}

pub fn content(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

pub fn has(result: &ToolExecutionResult, part: &str) -> bool {
    content(result).contains(part)
}

/// `result.metadata[name]`.
pub fn metadata<'a>(result: &'a ToolExecutionResult, name: &str) -> Option<&'a Value> {
    result.metadata.as_ref().and_then(|m| m.extra.get(name))
}

/// `/pattern/flags.test(text)`.
pub fn matches(text: &str, pattern: &str, flags: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    RegExp::from_str(pattern, flags).unwrap().test(&units)
}
