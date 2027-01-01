//! `agents/providers/provider-source-registry.ts`: the registry of official sources and what
//! their pages say about a provider.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_source_registry::{
    ProviderOfficialSignal, ProviderSignalKind,
};
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, Regex, len16, path, to_lower_case, trim};
use sb_log::{Meta, get_logger};

use super::js_value::{is_nullish, prop, to_text};
use super::provider_sources::PROVIDER_SOURCES_JSON;

/// Repo-relative location of the registry file, kept for config defaults.
pub const DEFAULT_PROVIDER_SOURCE_REGISTRY_PATH: &str =
    "src/agents/providers/provider-sources.json";

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderOfficialSource {
    pub url: JsString,
    /// Not checked by the original: whatever the file holds.
    pub label: Option<Value>,
    pub kind: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderSourceRegistry {
    pub version: f64,
    /// In the order of the original's object.
    pub providers: Vec<(String, Vec<ProviderOfficialSource>)>,
}

const SIGNAL_LINE_KEYWORDS: [&str; 15] = [
    r"\b(agent|swarm|multi-agent)\b|智能体",
    r"\btool(?:\s|-)?(calling|use)\b|\bfunction(?:\s|-)?calling\b|工具调用",
    r"\bjson(?:\s|-)?schema\b|\bjson(?:\s|-)?mode\b|\bstructured outputs?\b|结构化输出",
    r"\bmcp\b|\bmodel context protocol\b",
    r"\bplan\b|规划",
    r"\bloop\b|循环",
    r"\bhooks?\b",
    r"\breason(?:ing)?\b|\bthink(?:ing)?\b|推理|思考",
    r"\bsearch\b|\bgrounding\b|搜索",
    r"\bvision\b|\bmultimodal\b|视觉|多模态",
    r"\baudio\b|\bvideo\b|音频|视频",
    r"\bcoding?\b|\bcode execution\b|编码|代码执行",
    r"\bstream(?:ing)?\b|流式输出|流式",
    r"\bcache|caching\b|缓存",
    r"\bbrowser use\b|\bcomputer use\b",
];

const FEATURE_TAG_PATTERNS: [(&str, &str); 14] = [
    ("agents", r"\b(agent|swarm|multi-agent)\b|智能体"),
    (
        "tool-calling",
        r"\btool(?:\s|-)?(calling|use)\b|\bfunction(?:\s|-)?calling\b|工具调用",
    ),
    (
        "structured-output",
        r"\bjson(?:\s|-)?(schema|mode)\b|\bstructured outputs?\b|结构化输出",
    ),
    ("mcp", r"\bmcp\b|\bmodel context protocol\b"),
    ("planning", r"\bplan\b|规划"),
    ("loop", r"\bloop\b|循环"),
    ("hooks", r"\bhooks?\b"),
    (
        "reasoning",
        r"\breason(?:ing)?\b|\bthink(?:ing)?\b|推理|思考",
    ),
    ("search", r"\bsearch\b|\bgrounding\b|搜索"),
    (
        "multimodal",
        r"\bvision\b|\bmultimodal\b|\baudio\b|\bvideo\b|视觉|多模态|音频|视频",
    ),
    ("coding", r"\bcoding?\b|\bcode execution\b|编码|代码执行"),
    ("streaming", r"\bstream(?:ing)?\b|流式输出|流式"),
    ("caching", r"\bcache|caching\b|缓存"),
    ("computer-use", r"\bbrowser use\b|\bcomputer use\b"),
];

const COMMAND_RE: &str = r"(^|\s)(\/[a-z][a-z0-9-]{1,32})(?=\s|$)";
const MODEL_RE: &str = r"\b(?:gpt|gemini|claude|kimi|qwen|deepseek|mistral|llama|minimax|o1|o3|o4|opus|sonnet|haiku)[a-z0-9./-]{1,64}\b";

fn regex(source: &str, flags: &str) -> Result<Regex, AppError> {
    Regex::new(source, flags).map_err(|e| AppError::new(e.message))
}

fn infer_provider_from_model_id(model_id: &str) -> &'static str {
    let id = to_lower_case(model_id);
    let has = |needles: &[&str]| needles.iter().any(|needle| id.contains(needle));
    if has(&["claude", "opus", "sonnet", "haiku"]) {
        "claude"
    } else if has(&["gpt", "openai", "o1", "o3", "o4"]) {
        "openai"
    } else if has(&["gemini"]) {
        "gemini"
    } else if has(&["deepseek"]) {
        "deepseek"
    } else if has(&["qwen"]) {
        "qwen"
    } else if has(&["kimi", "moonshot"]) {
        "kimi"
    } else if has(&["mistral", "codestral", "pixtral"]) {
        "mistral"
    } else if has(&["groq"]) {
        "groq"
    } else if has(&["minimax"]) {
        "minimax"
    } else if has(&["together"]) {
        "together"
    } else if has(&["fireworks"]) {
        "fireworks"
    } else if has(&["ollama", "llama"]) {
        "ollama"
    } else {
        "unknown"
    }
}

fn sanitize_text(text: &str) -> Result<String, AppError> {
    let steps: [(&str, &str, &str); 11] = [
        (r"\r", "g", "\n"),
        (r"<script\b[^>]*>[\s\S]*?<\/script>", "giu", " "),
        (r"<style\b[^>]*>[\s\S]*?<\/style>", "giu", " "),
        (r"<[^>]+>", "g", "\n"),
        ("&nbsp;", "giu", " "),
        ("&amp;", "giu", "&"),
        ("&lt;", "giu", "<"),
        ("&gt;", "giu", ">"),
        ("&quot;", "giu", "\""),
        ("&#39;", "giu", "'"),
        (r"[ \t]+", "g", " "),
    ];
    let mut out = text.to_owned();
    for (source, flags, with) in steps {
        out = regex(source, flags)?
            .replace(&out, with)
            .map_err(|e| AppError::new(e.message))?;
    }
    let out = regex(r"\n{2,}", "g")?
        .replace(&out, "\n")
        .map_err(|e| AppError::new(e.message))?;
    Ok(trim(&out).to_owned())
}

fn normalize_source_text(kind: Option<&str>, content: &str) -> Result<String, AppError> {
    if kind == Some("json") {
        let pretty = json::parse(content)
            .ok()
            .and_then(|parsed| json::stringify_pretty(&parsed, "  ").ok());
        return Ok(pretty.unwrap_or_else(|| content.to_owned()));
    }
    sanitize_text(content)
}

/// A signal before it has its source: what [`signals_of`] finds.
pub(crate) struct Found {
    pub(crate) kind: ProviderSignalKind,
    pub(crate) title: String,
    pub(crate) value: String,
    pub(crate) tags: Vec<String>,
}

fn matches(re: &mut Regex, text: &str) -> Result<bool, AppError> {
    re.test(text).map_err(|e| AppError::new(e.message))
}

/// What `content` says about `provider`: at most 16 signals, one per kind and value.
pub(crate) fn signals_of(
    provider: &str,
    kind: Option<&str>,
    content: &str,
) -> Result<Vec<Found>, AppError> {
    let normalized = normalize_source_text(kind, content)?;
    let lines = normalized.split('\n').map(trim).filter(|l| !l.is_empty());
    let mut signals: Vec<Found> = Vec::new();

    let commands = regex(COMMAND_RE, "gimu")?
        .match_all(&normalized)
        .map_err(|e| AppError::new(e.message))?;
    for found in commands {
        let Some(Some(command)) = found.groups.get(2) else {
            continue;
        };
        let value = trim(command).to_owned();
        if value.is_empty() {
            continue;
        }
        // The match starts with "/", one unit.
        let name = value.get(1..).unwrap_or_default().to_owned();
        signals.push(Found {
            kind: ProviderSignalKind::Command,
            title: format!("Slash command {value}"),
            tags: vec!["slash-command".to_owned(), name],
            value,
        });
    }

    let mut keywords = SIGNAL_LINE_KEYWORDS
        .iter()
        .map(|source| regex(source, "iu"))
        .collect::<Result<Vec<_>, _>>()?;
    let mut tag_patterns = FEATURE_TAG_PATTERNS
        .iter()
        .map(|&(tag, source)| Ok((tag, regex(source, "iu")?)))
        .collect::<Result<Vec<_>, AppError>>()?;
    for line in lines {
        let length = len16(line);
        if !(18..=180).contains(&length)
            || line.starts_with('{')
            || line.starts_with('[')
            || line.contains("\"object\"")
        {
            continue;
        }
        let mut keep = false;
        for re in &mut keywords {
            if matches(re, line)? {
                keep = true;
                break;
            }
        }
        if !keep {
            continue;
        }
        let mut tags = Vec::new();
        for (tag, re) in &mut tag_patterns {
            if matches(re, line)? {
                tags.push((*tag).to_owned());
            }
        }
        if tags.is_empty() {
            continue;
        }
        signals.push(Found {
            kind: ProviderSignalKind::Feature,
            title: line.to_owned(),
            value: to_lower_case(line),
            tags,
        });
    }

    let models = regex(MODEL_RE, "giu")?
        .match_all(&normalized)
        .map_err(|e| AppError::new(e.message))?;
    let wanted = to_lower_case(provider);
    for found in models {
        let Some(Some(whole)) = found.groups.first() else {
            continue;
        };
        let value = trim(whole).to_owned();
        if value.is_empty() || infer_provider_from_model_id(&value) != wanted {
            continue;
        }
        signals.push(Found {
            kind: ProviderSignalKind::Model,
            title: format!("Model {value}"),
            tags: vec!["model".to_owned()],
            value,
        });
    }

    let mut seen: Vec<(ProviderSignalKind, String)> = Vec::new();
    signals.retain(|signal| {
        let key = (signal.kind, to_lower_case(&signal.value));
        let new = !seen.contains(&key);
        if new {
            seen.push(key);
        }
        new
    });
    signals.truncate(16);
    Ok(signals)
}

pub fn extract_provider_official_signals(
    provider: &str,
    source: &ProviderOfficialSource,
    content: &str,
) -> Result<Vec<ProviderOfficialSignal>, AppError> {
    let url = source.url.to_string_lossy();
    let label = source
        .label
        .as_ref()
        .filter(|label| !is_nullish(label))
        .map_or_else(|| url.clone(), |label| to_text(label).to_string_lossy());
    Ok(signals_of(provider, source.kind.as_deref(), content)?
        .into_iter()
        .map(|found| ProviderOfficialSignal {
            kind: found.kind,
            title: found.title,
            value: found.value,
            url: url.clone(),
            source_label: label.clone(),
            tags: found.tags,
        })
        .collect())
}

fn provider_source(value: &Value) -> Option<ProviderOfficialSource> {
    let object = value.as_object()?;
    let url = object.get("url")?.as_str()?.clone();
    let kind = match object.get("kind") {
        None => "html".to_owned(),
        Some(Value::String(kind)) => {
            let kind = kind.to_utf8()?;
            ["html", "markdown", "json", "text"]
                .contains(&kind.as_str())
                .then_some(kind)?
        }
        Some(_) => return None,
    };
    Some(ProviderOfficialSource {
        url,
        label: object.get("label").cloned(),
        kind: Some(kind),
    })
}

/// The registry of a file's text. An `Err` is the message of what the original threw.
fn registry_of(text: &str) -> Result<ProviderSourceRegistry, String> {
    let parsed = json::parse(text).map_err(|e| e.message)?;
    if matches!(parsed, Value::Null) {
        return Err("Cannot read properties of null (reading 'providers')".to_owned());
    }
    let mut providers = Object::new();
    let mut valid: Vec<Vec<ProviderOfficialSource>> = Vec::new();
    let mut add = |name: &JsString, sources: &Value| {
        let Some(items) = sources.as_array() else {
            return;
        };
        let sources: Vec<_> = items.iter().filter_map(provider_source).collect();
        if sources.is_empty() {
            return;
        }
        let name = to_lower_case(&name.to_string_lossy());
        // Assigning `__proto__` sets the object's prototype: no property is added.
        if name == "__proto__" {
            return;
        }
        match providers.get(name.as_str()).and_then(Value::as_number) {
            Some(at) => {
                if let Some(slot) = valid.get_mut(at as usize) {
                    *slot = sources;
                }
            }
            None => {
                providers.insert(name.as_str(), valid.len() as f64);
                valid.push(sources);
            }
        }
    };
    match parsed.get("providers") {
        Some(Value::Object(entries)) => {
            for (name, sources) in entries.iter() {
                add(name, sources);
            }
        }
        Some(Value::Array(entries)) => {
            for (index, sources) in entries.iter().enumerate() {
                add(&JsString::from(index.to_string().as_str()), sources);
            }
        }
        _ => {}
    }
    let providers = providers
        .iter()
        .filter_map(|(name, at)| {
            let sources = valid.get(at.as_number()? as usize)?.clone();
            Some((name.to_string_lossy(), sources))
        })
        .collect();
    let version = prop(Some(&parsed), "version").as_number().unwrap_or(1.0);
    Ok(ProviderSourceRegistry { version, providers })
}

fn empty() -> ProviderSourceRegistry {
    ProviderSourceRegistry {
        version: 1.0,
        providers: Vec::new(),
    }
}

/// `readFileSync(path, "utf8")`, with Node's message.
fn read_file(file: &str) -> Result<String, String> {
    // Windows will not open a directory (`EPERM`); libuv does, and fails the read.
    if cfg!(windows) && std::path::Path::new(file).is_dir() {
        return Err("EISDIR: illegal operation on a directory, read".to_owned());
    }
    match std::fs::read(file) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) => {
            let reason = sb_log::node_fs::reason(&error);
            Err(if reason.starts_with("EISDIR") {
                format!("{reason}, read")
            } else {
                format!("{reason}, open '{file}'")
            })
        }
    }
}

/// No path, and the repo-relative default, mean the shipped registry.
pub fn load_provider_source_registry(
    registry_path: Option<&str>,
) -> Result<ProviderSourceRegistry, AppError> {
    let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
    let explicit = registry_path.filter(|p| *p != DEFAULT_PROVIDER_SOURCE_REGISTRY_PATH);
    let resolved = explicit.map(|given| {
        path::resolve(&[given], || {
            std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
    });
    let warn = |message: &str, entries: [(&str, Option<&str>); 2]| {
        let mut meta = Meta::new();
        for (key, value) in entries {
            if let Some(value) = value {
                meta.insert(key, value);
            }
        }
        // A log call never fails its caller here.
        let _ = logger.warn(message, Some(meta));
    };
    if let Some(file) = &resolved
        && !std::path::Path::new(file).exists()
    {
        warn(
            "Provider source registry file not found",
            [("registryPath", Some(file)), ("error", None)],
        );
        return Ok(empty());
    }
    let read = match &resolved {
        Some(file) => read_file(file),
        None => Ok(PROVIDER_SOURCES_JSON.to_owned()),
    };
    match read.and_then(|text| registry_of(&text)) {
        Ok(registry) => Ok(registry),
        Err(error) => {
            warn(
                "Failed to load provider source registry",
                [
                    ("registryPath", resolved.as_deref()),
                    ("error", Some(error.as_str())),
                ],
            );
            Ok(empty())
        }
    }
}
