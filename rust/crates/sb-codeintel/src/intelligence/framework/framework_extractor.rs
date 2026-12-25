//! `intelligence/framework/framework-extractor.ts`: what both extractors share.

use std::path::Path;

use sb_js::JsString;
use sb_js::json::{self, Value};

use super::framework_types::FrameworkPackageConfig;
use super::process::exec_file_sync;
use super::text::truthy;

/// What `FrameworkExtractor` holds. `source_origin` is the caller's knowledge.
#[derive(Clone, Debug)]
pub struct ExtractorBase {
    pub source_path: String,
    pub package_config: FrameworkPackageConfig,
    pub source_origin: String,
}

impl ExtractorBase {
    /// The version of `package.json`: whatever truthy value it holds, or `null`.
    pub fn detect_version(&self) -> Value {
        let path = sb_js::path::join(&[&self.source_path, "package.json"]);
        if !Path::new(&path).exists() {
            return Value::Null;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            return Value::Null;
        };
        match json::parse(&String::from_utf8_lossy(&bytes)) {
            Ok(package) => package
                .get("version")
                .filter(|v| truthy(v))
                .cloned()
                .unwrap_or(Value::Null),
            Err(_) => Value::Null,
        }
    }

    /// `git rev-parse HEAD` in the source.
    pub fn detect_git_hash(&self) -> Value {
        match exec_file_sync(
            "git",
            &["rev-parse", "HEAD"],
            Some(&self.source_path),
            5000,
            false,
            &[],
        ) {
            Ok(out) => Value::from(JsString::from(sb_js::trim(&out))),
            Err(_) => Value::Null,
        }
    }
}
