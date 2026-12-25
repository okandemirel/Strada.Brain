//! `rag/embeddings/embedding-resolver.ts`: which embedding provider `EMBEDDING_PROVIDER` and
//! `PROVIDER_CHAIN` select.

use std::rc::Rc;

use sb_config::config::config_types::Config;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_net::net::Fetch;
use sb_providers::agents::providers::provider_registry::PROVIDER_PRESETS;
use sb_values::common::constants::{EMBEDDING_PRESETS, EmbeddingPreset};

use super::ollama_embeddings::{OllamaEmbeddingOptions, OllamaEmbeddingProvider};
use super::openai_embeddings::{
    OpenAIEmbeddingOptions, OpenAIEmbeddingProvider, known_embedding_dimensions,
};

/// The provider chosen, of one of the two classes.
#[derive(Clone)]
pub enum ResolvedEmbeddingProvider {
    OpenAI(OpenAIEmbeddingProvider),
    Ollama(OllamaEmbeddingProvider),
}

impl ResolvedEmbeddingProvider {
    pub fn into_provider(self) -> Rc<dyn IEmbeddingProvider> {
        match self {
            Self::OpenAI(provider) => Rc::new(provider),
            Self::Ollama(provider) => Rc::new(provider),
        }
    }
}

#[derive(Clone)]
pub struct EmbeddingResolution {
    pub provider: ResolvedEmbeddingProvider,
    pub source: String,
}

fn env_key(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "openai" => "OPENAI_API_KEY",
        "deepseek" => "DEEPSEEK_API_KEY",
        "mistral" => "MISTRAL_API_KEY",
        "together" => "TOGETHER_API_KEY",
        "fireworks" => "FIREWORKS_API_KEY",
        "qwen" => "QWEN_API_KEY",
        "gemini" => "GEMINI_API_KEY",
        _ => return None,
    })
}

/// The API key of each provider name, from the config.
pub fn collect_api_keys(config: &Config) -> [(&'static str, Option<String>); 16] {
    [
        ("claude", config.anthropic_api_key.clone()),
        ("anthropic", config.anthropic_api_key.clone()),
        ("openai", config.openai_api_key.clone()),
        ("deepseek", config.deepseek_api_key.clone()),
        ("qwen", config.qwen_api_key.clone()),
        ("kimi", config.kimi_api_key.clone()),
        ("minimax", config.minimax_api_key.clone()),
        ("groq", config.groq_api_key.clone()),
        ("mistral", config.mistral_api_key.clone()),
        ("together", config.together_api_key.clone()),
        ("fireworks", config.fireworks_api_key.clone()),
        ("gemini", config.gemini_api_key.clone()),
        ("opencode", config.opencode_api_key.clone()),
        ("opencode2", config.opencode2_api_key.clone()),
        ("opencode3", config.opencode3_api_key.clone()),
        ("openrouter", config.openrouter_api_key.clone()),
    ]
}

type ApiKeys = [(&'static str, Option<String>)];

/// The key of a provider, when it has one that is not empty.
fn key_of<'a>(keys: &'a ApiKeys, name: &str) -> Option<&'a str> {
    keys.iter()
        .find(|(of, _)| *of == name)
        .and_then(|(_, key)| key.as_deref())
        .filter(|key| !key.is_empty())
}

fn preset_of(name: &str) -> Option<&'static EmbeddingPreset> {
    EMBEDDING_PRESETS
        .iter()
        .find(|(of, _)| *of == name)
        .map(|(_, preset)| preset)
}

fn supported(name: &str) -> bool {
    preset_of(name).is_some_and(|preset| preset.supported)
}

#[derive(Clone, Copy)]
struct CreateOptions<'a> {
    model_override: Option<&'a str>,
    base_url_override: Option<&'a str>,
    dimensions_override: Option<f64>,
    source_prefix: &'a str,
}

/// Nothing for a provider without embeddings or without its API key.
fn create(
    name: &str,
    keys: &ApiKeys,
    options: CreateOptions<'_>,
    fetch: &Rc<dyn Fetch>,
) -> Option<EmbeddingResolution> {
    let preset = preset_of(name).filter(|preset| preset.supported)?;
    let source = format!("{}:{name}", options.source_prefix);

    if name == "ollama" {
        // The configured model defaults to an OpenAI name, which Ollama would refuse.
        let model = options.model_override.filter(|model| {
            let looks_like_openai = model
                .get(..b"text-embedding-".len())
                .is_some_and(|head| head.eq_ignore_ascii_case("text-embedding-"));
            !looks_like_openai
        });
        let provider = OllamaEmbeddingProvider::new(
            OllamaEmbeddingOptions {
                model: Some(model.unwrap_or(preset.model).to_owned()),
                base_url: options.base_url_override.map(str::to_owned),
            },
            fetch.clone(),
        );
        return Some(EmbeddingResolution {
            provider: ResolvedEmbeddingProvider::Ollama(provider),
            source,
        });
    }

    let api_key = key_of(keys, name)?.to_owned();
    let base_url = options.base_url_override.or_else(|| {
        PROVIDER_PRESETS
            .iter()
            .find(|provider| provider.name == name)
            .map(|provider| provider.base_url)
    });
    let request_dimensions = options
        .dimensions_override
        .filter(|d| *d != 0.0 && preset.supported_dimensions.contains(d));
    // The preset's size is that of its own model only.
    let model = options.model_override.unwrap_or(preset.model);
    let dimensions = if model == preset.model {
        preset.dimensions
    } else {
        known_embedding_dimensions(model).unwrap_or(preset.dimensions)
    };
    let provider = OpenAIEmbeddingProvider::new(
        OpenAIEmbeddingOptions {
            api_key,
            model: Some(model.to_owned()),
            base_url: base_url.map(str::to_owned),
            dimensions: Some(dimensions),
            request_dimensions,
            batch_size: Some(preset.max_batch_size),
            label: Some(preset.label.to_owned()),
        },
        fetch.clone(),
    );
    Some(EmbeddingResolution {
        provider: ResolvedEmbeddingProvider::OpenAI(provider),
        source,
    })
}

const AUTO_FALLBACK_ORDER: [&str; 8] = [
    "gemini",
    "openai",
    "deepseek",
    "mistral",
    "together",
    "fireworks",
    "qwen",
    "ollama",
];

/// The names of the chain, trimmed and lower-cased; an empty chain has none.
fn chain_names(config: &Config) -> Vec<String> {
    match config.provider_chain.as_deref() {
        Some(chain) if !chain.is_empty() => chain
            .split(',')
            .map(|s| sb_js::to_lower_case(sb_js::trim(s)))
            .collect(),
        _ => Vec::new(),
    }
}

/// Why no provider was resolved, for the parts named by `consumers_label`.
pub fn describe_embedding_resolution_failure(config: &Config, consumers_label: &str) -> String {
    let provider = config.rag.provider.as_str();
    let keys = collect_api_keys(config);
    let head = format!("Embeddings unavailable for {consumers_label}:");

    if provider != "auto" {
        if !supported(provider) {
            return format!("{head} EMBEDDING_PROVIDER={provider} does not support embeddings.");
        }
        if provider == "ollama" {
            return format!(
                "{head} Ollama embeddings are configured but the local Ollama endpoint is not usable."
            );
        }
        let key = env_key(provider).unwrap_or("a matching credential");
        return format!("{head} EMBEDDING_PROVIDER={provider} requires {key}.");
    }

    let mut chain = chain_names(config);
    chain.retain(|name| !name.is_empty());
    let supported_in_chain: Vec<&str> = chain
        .iter()
        .map(String::as_str)
        .filter(|name| supported(name))
        .collect();
    let missing: Vec<&str> = supported_in_chain
        .iter()
        .copied()
        .filter(|name| *name != "ollama" && key_of(&keys, name).is_none())
        .collect();

    if supported_in_chain.is_empty() {
        let label = if chain.is_empty() {
            "(empty)".to_owned()
        } else {
            chain.join(", ")
        };
        return format!(
            "{head} PROVIDER_CHAIN only contains non-embedding providers ({label}). \
             Configure an embedding-capable provider such as Gemini, OpenAI, Mistral, Together, Fireworks, Qwen, or Ollama."
        );
    }

    if !missing.is_empty() {
        let env_keys: Vec<&str> = missing.iter().filter_map(|name| env_key(name)).collect();
        return format!(
            "{head} embedding-capable providers in PROVIDER_CHAIN are missing credentials ({}). \
             Add {} or set EMBEDDING_PROVIDER=ollama for local embeddings.",
            missing.join(", "),
            env_keys.join(", ")
        );
    }

    let standalone = AUTO_FALLBACK_ORDER.iter().any(|name| {
        *name != "ollama" && !supported_in_chain.contains(name) && key_of(&keys, name).is_some()
    });
    if !standalone {
        return format!(
            "{head} no standalone embedding credential is configured outside the response chain. \
             Add GEMINI_API_KEY or OPENAI_API_KEY, or configure local Ollama embeddings."
        );
    }

    format!("{head} no usable embedding-capable provider could be initialized.")
}

/// An explicit provider; or, for `auto`, the first of the chain that embeds, then any
/// configured one in a fixed order, Ollama last.
pub fn resolve_embedding_provider(
    config: &Config,
    fetch: Rc<dyn Fetch>,
) -> Option<EmbeddingResolution> {
    let provider = config.rag.provider.as_str();
    let keys = collect_api_keys(config);
    let auto = CreateOptions {
        model_override: config.rag.model.as_deref(),
        base_url_override: None,
        dimensions_override: config.rag.dimensions,
        source_prefix: "auto",
    };

    if provider != "auto" {
        let explicit = CreateOptions {
            base_url_override: config.rag.base_url.as_deref(),
            source_prefix: "explicit",
            ..auto
        };
        return create(provider, &keys, explicit, &fetch);
    }

    let chain = chain_names(config);
    if let Some(found) = chain
        .iter()
        .find_map(|name| create(name, &keys, auto, &fetch))
    {
        return Some(found);
    }

    let fallback = CreateOptions {
        source_prefix: if chain.is_empty() {
            "auto"
        } else {
            "auto-fallback"
        },
        ..auto
    };
    AUTO_FALLBACK_ORDER
        .iter()
        .filter(|name| !chain.iter().any(|tried| tried == *name))
        .find_map(|name| create(name, &keys, fallback, &fetch))
}
