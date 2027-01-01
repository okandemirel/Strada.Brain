//! `intelligence/framework/framework-extractor-mcp.ts`: regexes over the MCP sources.

use std::future::ready;

use sb_js::{JsError, JsString, Regex};
use sb_log::get_logger_safe;
use sb_rt::{date_now, set_immediate, start};

use super::framework_extractor::ExtractorBase;
use super::framework_files::{find, real_path, relative};
use super::framework_types::{
    ClassInfo, ExportedFunction, FrameworkApiSnapshot, FrameworkPackageConfig, InterfaceInfo,
    PromptInfo, ResourceInfo, ToolInfo,
};
use crate::read::read_utf8;

struct Patterns {
    class: Regex,
    function: Regex,
    interface: Regex,
    name: Regex,
    description: Regex,
    uri: Regex,
    properties: Regex,
    key: Regex,
}

impl Patterns {
    fn new() -> Result<Self, JsError> {
        Ok(Self {
            class: Regex::new(r"export\s+class\s+(\w+)", "g")?,
            function: Regex::new(r"export\s+(?:async\s+)?function\s+(\w+)\s*(\([^)]*\))", "g")?,
            interface: Regex::new(r"export\s+interface\s+(\w+)", "g")?,
            name: Regex::new(r#"name\s*[:=]\s*["']([^"']+)["']"#, "")?,
            description: Regex::new(r#"description\s*[:=]\s*["']([^"']+)["']"#, "")?,
            uri: Regex::new(r#"uri\s*[:=]\s*["']([^"']+)["']"#, "")?,
            properties: Regex::new(r"properties\s*:\s*\{([^}]+)\}", "s")?,
            key: Regex::new(r"(\w+)\s*:", "g")?,
        })
    }
}

/// The first group of the first match.
fn first(pattern: &mut Regex, content: &str) -> Result<Option<String>, JsError> {
    Ok(pattern
        .exec(content)?
        .and_then(|m| m.groups.get(1).cloned().flatten()))
}

fn group(captures: &sb_js::Captures, i: usize) -> JsString {
    captures
        .groups
        .get(i)
        .cloned()
        .flatten()
        .unwrap_or_default()
        .as_str()
        .into()
}

/// The property names of the first `properties: {…}`.
fn input_schema_keys(patterns: &mut Patterns, content: &str) -> Result<Vec<JsString>, JsError> {
    let Some(properties) = first(&mut patterns.properties, content)? else {
        return Ok(Vec::new());
    };
    Ok(patterns
        .key
        .match_all(&properties)?
        .iter()
        .map(|m| group(m, 1))
        .collect())
}

/// `MCPFrameworkExtractor`.
#[derive(Clone, Debug)]
pub struct McpFrameworkExtractor {
    pub base: ExtractorBase,
}

impl McpFrameworkExtractor {
    pub fn new(
        source_path: impl Into<String>,
        package_config: FrameworkPackageConfig,
        source_origin: impl Into<String>,
    ) -> Self {
        Self {
            base: ExtractorBase {
                source_path: source_path.into(),
                package_config,
                source_origin: source_origin.into(),
            },
        }
    }

    /// The tools, resources, prompts and exports of the package.
    ///
    /// # Errors
    ///
    /// A source folder that cannot be resolved, or a glob that throws.
    pub async fn extract(self) -> Result<FrameworkApiSnapshot, JsError> {
        let logger = get_logger_safe();
        // Each file call of the original is answered on a later turn of its loop.
        let resolved = ready(real_path(&self.base.source_path)).await;
        set_immediate().await;
        let resolved = resolved?;
        let base = self.base.clone();
        let version = start(ready(base.detect_version())).await;
        let git_hash = self.base.detect_git_hash();

        let config = &self.base.package_config;
        let files = ready(find(&resolved, &config.file_glob, &config.ignore_globs)).await;
        set_immediate().await;
        let files = files?;
        let mut patterns = Patterns::new()?;

        let mut namespaces: Vec<String> = Vec::new();
        let mut classes = Vec::new();
        let mut interfaces = Vec::new();
        let mut functions = Vec::new();
        let mut tools = Vec::new();
        let mut resources = Vec::new();
        let mut prompts = Vec::new();
        let mut parsed = 0usize;

        for file_path in &files {
            let rel = relative(&resolved, file_path);
            let read = ready(read_utf8(file_path)).await;
            set_immediate().await;
            let content = match read {
                Ok(content) => content,
                Err(e) => {
                    let _ = logger.debug(format!("Skipping {rel}: {}", e.message), None);
                    continue;
                }
            };
            parsed += 1;

            let module = rel.strip_suffix(".ts").unwrap_or(&rel).replace('\\', "/");
            let module_js = JsString::from(module.as_str());

            // Module paths stand for namespaces.
            if let Some((directory, _)) = module.rsplit_once('/')
                && !namespaces.iter().any(|n| n == directory)
            {
                namespaces.push(directory.to_owned());
            }

            for found in patterns.class.match_all(&content)? {
                classes.push(ClassInfo {
                    name: group(&found, 1),
                    namespace: module_js.clone(),
                    base_types: Vec::new(),
                    is_abstract: false,
                });
            }
            for found in patterns.interface.match_all(&content)? {
                interfaces.push(InterfaceInfo {
                    name: group(&found, 1),
                    namespace: module_js.clone(),
                    methods: Vec::new(),
                });
            }
            for found in patterns.function.match_all(&content)? {
                let mut signature = group(&found, 1);
                signature.push(&group(&found, 2));
                functions.push(ExportedFunction {
                    name: group(&found, 1),
                    module: module_js.clone(),
                    signature,
                });
            }

            if rel.contains("tools/") || rel.contains("tool") {
                let name = first(&mut patterns.name, &content)?;
                let description = first(&mut patterns.description, &content)?;
                if let Some(name) = name {
                    tools.push(ToolInfo {
                        name: name.as_str().into(),
                        description: description.unwrap_or_default().as_str().into(),
                        input_schema_keys: input_schema_keys(&mut patterns, &content)?,
                    });
                }
            }
            if rel.contains("resources/") || rel.contains("resource") {
                let name = first(&mut patterns.name, &content)?;
                let uri = first(&mut patterns.uri, &content)?;
                let description = first(&mut patterns.description, &content)?;
                if let (Some(name), Some(uri)) = (name, uri) {
                    resources.push(ResourceInfo {
                        name: name.as_str().into(),
                        uri: uri.as_str().into(),
                        description: description.unwrap_or_default().as_str().into(),
                    });
                }
            }
            if rel.contains("prompts/") || rel.contains("prompt") {
                let name = first(&mut patterns.name, &content)?;
                let description = first(&mut patterns.description, &content)?;
                if let Some(name) = name {
                    prompts.push(PromptInfo {
                        name: name.as_str().into(),
                        description: description.unwrap_or_default().as_str().into(),
                    });
                }
            }
        }

        namespaces.sort_by(|a, b| sb_js::cmp16(a, b));
        Ok(FrameworkApiSnapshot {
            package_id: config.package_id.clone(),
            package_name: config.display_name.as_str().into(),
            version,
            git_hash,
            namespaces: namespaces.iter().map(|n| n.as_str().into()).collect(),
            base_classes: Vec::new(),
            attributes: Vec::new(),
            interfaces,
            enums: Vec::new(),
            classes,
            structs: Vec::new(),
            exported_functions: functions,
            tools,
            resources,
            prompts,
            extracted_at: date_now(),
            source_path: self.base.source_path.clone(),
            source_origin: self.base.source_origin.clone(),
            source_language: "typescript".to_owned(),
            file_count: parsed as f64,
        })
    }
}
