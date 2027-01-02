//! `intelligence/framework/framework-extractor-csharp.ts`.

use std::future::ready;

use sb_js::json::Value;
use sb_js::{JsError, JsString};
use sb_log::get_logger_safe;
use sb_rt::{date_now, set_immediate, start};

use super::framework_drift::{concat, unique};
use super::framework_extractor::ExtractorBase;
use super::framework_files::{find, real_path, relative};
use super::framework_types::{
    ClassInfo, EnumInfo, FrameworkApiSnapshot, FrameworkPackageConfig, InterfaceInfo, NameMap,
    StructInfo,
};
use super::text::remove_all;
use crate::intelligence::csharp_deep_parser::{
    CSharpAst, NotParsed, get_classes, get_enums, get_interfaces, get_methods, get_structs,
    parse_deep,
};
use crate::read::read_utf8;

/// `Foo<T1, T2>`.
fn display_name(name: &JsString, generics: &[JsString]) -> JsString {
    if generics.is_empty() {
        return name.clone();
    }
    let list = super::framework_drift::join(generics, ", ");
    concat(&[name, &"<".into(), &list, &">".into()])
}

/// The namespace a type lives in.
fn resolve_namespace(ast: &CSharpAst, type_name: &JsString) -> JsString {
    ast.namespaces
        .iter()
        .find(|ns| ns.members.iter().any(|m| m.name() == type_name))
        .map(|ns| ns.name.clone())
        .unwrap_or_default()
}

/// The names filed under `key`, at the place the key took when it was first set.
fn entry<'a>(map: &'a mut NameMap, key: &JsString) -> &'a mut Vec<JsString> {
    let at = match map.iter().position(|(k, _)| k == key) {
        Some(at) => at,
        None => {
            map.push((key.clone(), Vec::new()));
            map.len() - 1
        }
    };
    &mut map[at].1
}

/// `CSharpFrameworkExtractor`.
#[derive(Clone, Debug)]
pub struct CSharpFrameworkExtractor {
    pub base: ExtractorBase,
}

impl CSharpFrameworkExtractor {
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

    /// The API of the package as its sources declare it.
    ///
    /// # Errors
    ///
    /// A source folder that cannot be resolved, a glob that throws, or a logger that does.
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

        let mut namespaces: Vec<JsString> = Vec::new();
        let mut base_classes: NameMap = Vec::new();
        let mut attributes: NameMap = Vec::new();
        let mut interfaces = Vec::new();
        let mut enums = Vec::new();
        let mut classes = Vec::new();
        let mut structs = Vec::new();
        let mut parsed = 0usize;

        for file_path in &files {
            let shown = relative(&resolved, file_path);
            let read = ready(read_utf8(file_path)).await;
            set_immediate().await;
            let ast = read.map_err(|e| e.message).and_then(|content| {
                let units: Vec<u16> = content.encode_utf16().collect();
                parse_deep(&units, &shown).map_err(|e| e.message)
            });
            let ast = match ast {
                Ok(ast) => ast,
                Err(message) => {
                    logger.debug(format!("Skipping {shown}: {message}"), None)?;
                    continue;
                }
            };
            if let Some(skipped) = &ast.not_parsed {
                logger.warn(
                    format!(
                        "Framework extraction did not parse {shown}: {} ({} > {} bytes); its types are absent from the snapshot",
                        NotParsed::REASON,
                        skipped.content_length,
                        skipped.limit
                    ),
                    None,
                )?;
                continue;
            }
            parsed += 1;

            namespaces.extend(
                ast.namespaces
                    .iter()
                    .filter(|ns| !ns.name.is_empty())
                    .map(|ns| ns.name.clone()),
            );

            for class in get_classes(&ast) {
                classes.push(ClassInfo {
                    name: display_name(&class.name, &class.generic_params),
                    namespace: resolve_namespace(&ast, &class.name),
                    base_types: class.base_types.clone(),
                    is_abstract: class
                        .modifiers
                        .iter()
                        .any(|m| m.to_string_lossy() == "abstract"),
                });
                if let Some(first) = class.base_types.first() {
                    let variants = entry(&mut base_classes, &remove_all("<[^>]+>", first)?);
                    if !variants.contains(first) {
                        variants.push(first.clone());
                    }
                }
                if !class.attributes.is_empty() {
                    *entry(&mut attributes, &class.name) =
                        class.attributes.iter().map(|a| a.name.clone()).collect();
                }
            }
            for found in get_structs(&ast) {
                structs.push(StructInfo {
                    name: display_name(&found.name, &found.generic_params),
                    namespace: resolve_namespace(&ast, &found.name),
                    base_types: found.base_types.clone(),
                });
            }
            for found in get_interfaces(&ast) {
                interfaces.push(InterfaceInfo {
                    name: display_name(&found.name, &found.generic_params),
                    namespace: resolve_namespace(&ast, &found.name),
                    methods: get_methods(found).iter().map(|m| m.name.clone()).collect(),
                });
            }
            for found in get_enums(&ast) {
                enums.push(EnumInfo {
                    name: found.name.clone(),
                    namespace: resolve_namespace(&ast, &found.name),
                    values: found.values.clone(),
                });
            }
        }

        // The base name first, then its variants.
        for (key, variants) in &mut base_classes {
            let mut all = vec![key.clone()];
            all.extend(variants.drain(..).filter(|v| v != key));
            *variants = all;
        }
        let mut namespaces: Vec<JsString> = unique(&namespaces).0.into_iter().cloned().collect();
        namespaces.sort_by(|a, b| a.units().cmp(b.units()));

        Ok(FrameworkApiSnapshot {
            package_id: config.package_id.clone(),
            package_name: config.display_name.as_str().into(),
            version,
            git_hash,
            namespaces,
            base_classes,
            attributes,
            interfaces,
            enums,
            classes,
            structs,
            exported_functions: Vec::new(),
            tools: Vec::new(),
            resources: Vec::new(),
            prompts: Vec::new(),
            extracted_at: date_now(),
            source_path: self.base.source_path.clone(),
            source_origin: self.base.source_origin.clone(),
            source_language: "csharp".to_owned(),
            file_count: parsed as f64,
        })
    }
}

/// `${value}` of a version or hash, for a line of the log.
pub(crate) fn shown(value: &Value, fallback: &str) -> String {
    match value {
        Value::Null | Value::Undefined => fallback.to_owned(),
        other => {
            sb_js::template_string(other, &mut sb_js::DepthGuard::new(1000)).unwrap_or_default()
        }
    }
}
