//! What the integration tests of this crate share.

// Each test binary uses its own part of this.
#![allow(dead_code, clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::{Value, parse, stringify};
use sb_nodehost::helper::{Helper, HelperSpec};

/// A folder of its own, removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "sb-nodehost-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(sb_log::node_fs::canonicalize(path).unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// `relative` is written with `/`; the result has this system's separators.
    pub fn at(&self, relative: &str) -> String {
        let path = relative
            .split('/')
            .fold(self.0.clone(), |path, part| path.join(part));
        path.to_str().unwrap().to_owned()
    }

    /// Writes a file, making its folders.
    pub fn write(&self, relative: &str, content: &str) -> String {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        self.at(relative)
    }

    pub fn dir(&self, relative: &str) -> String {
        fs::create_dir_all(self.0.join(relative)).unwrap();
        self.at(relative)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn helper_spec() -> HelperSpec {
    HelperSpec {
        node: "node".to_owned(),
        script: format!("{}/nodehost/host.mjs", env!("CARGO_MANIFEST_DIR")),
        cwd: None,
    }
}

pub fn helper() -> Helper {
    Helper::new(helper_spec())
}

pub fn context() -> ToolContext {
    ToolContext {
        project_path: "/tmp".to_owned(),
        working_directory: "/tmp".to_owned(),
        read_only: false,
        ..ToolContext::default()
    }
}

pub mod node1;

/// `value` with `from` replaced by `to` in every text, keys included.
pub fn masked(value: &Value, from: &str, to: &str) -> Value {
    // As the two are spelled inside a JSON text: a Windows path has its `\` doubled there.
    let escaped = |text: &str| {
        let quoted = stringify(&Value::from(text)).unwrap();
        let inside = quoted.strip_prefix('"').and_then(|q| q.strip_suffix('"'));
        inside.unwrap_or_default().to_owned()
    };
    let mut text = stringify(value)
        .unwrap()
        .replace(&escaped(from), &escaped(to));
    if cfg!(windows) && from != "<root>" {
        text = with_slashes(&text, to);
    }
    parse(&text).unwrap()
}

/// The recording writes what is under a marker such as `<root>` with `/`; the product joins it as the system does.
// The lengths here are byte indexes into the text.
#[allow(clippy::disallowed_methods)]
fn with_slashes(json: &str, marker: &str) -> String {
    let mut parts = json.split(marker);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part.find(['"', ' ', '\'']).unwrap_or(part.len());
        // A backslash before the end escapes what ends the path.
        let end = part.get(..end).unwrap_or(part).trim_end_matches('\\').len();
        let (path, rest) = part.split_at(end);
        out.push_str(marker);
        // Twice over where the path is in a JSON text that is itself in one.
        out.push_str(&path.replace("\\\\\\\\", "/").replace("\\\\", "/"));
        out.push_str(rest);
    }
    out
}
