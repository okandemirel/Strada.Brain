//! `config/presets.ts`: the system presets and the models each provider offers.

use sb_js::json::{Object, Value};

/// A price per million tokens, in and out, and the model it is for.
#[derive(Debug, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub model: &'static str,
}

#[derive(Debug, PartialEq)]
pub struct SystemPreset {
    pub name: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// At about 50 messages a day, 2K tokens in and 1K out.
    pub estimated_monthly_cost: &'static str,
    /// Comma separated, the first is the primary.
    pub provider_chain: &'static str,
    /// Provider and its model, in the order they are listed.
    pub provider_models: &'static [(&'static str, &'static str)],
    pub delegation_tier_local: &'static str,
    pub delegation_tier_cheap: &'static str,
    pub delegation_tier_standard: &'static str,
    pub delegation_tier_premium: &'static str,
    pub embedding_provider: &'static str,
    pub embedding_model: &'static str,
    pub embedding_base_url: Option<&'static str>,
    pub chat_price: Price,
    /// Dollars per million tokens and the model.
    pub embedding_price: (f64, &'static str),
    pub cheap_price: Price,
    pub premium_price: Price,
}

#[derive(Debug, PartialEq)]
pub struct ModelOption {
    pub model: &'static str,
    pub label: &'static str,
    /// `budget`, `standard` or `premium`.
    pub tier: &'static str,
    pub input_per_1m: f64,
    pub output_per_1m: f64,
    pub context_window: &'static str,
    pub notes: &'static str,
}

/// Cheapest first. Prices verified March 2026.
pub static SYSTEM_PRESETS: &[SystemPreset] = &[
    SystemPreset {
        name: "free",
        label: "Free (Local Only)",
        description: "Ollama local models only. No API costs. Requires ~8GB RAM for llama3.3.",
        estimated_monthly_cost: "$0",
        provider_chain: "ollama",
        provider_models: &[("ollama", "llama3.3")],
        delegation_tier_local: "ollama:llama3.3",
        delegation_tier_cheap: "ollama:llama3.3",
        delegation_tier_standard: "ollama:llama3.3",
        delegation_tier_premium: "ollama:llama3.3",
        embedding_provider: "ollama",
        embedding_model: "nomic-embed-text",
        embedding_base_url: None,
        chat_price: Price {
            input: 0.0,
            output: 0.0,
            model: "llama3.3 (local)",
        },
        embedding_price: (0.0, "nomic-embed-text (local)"),
        cheap_price: Price {
            input: 0.0,
            output: 0.0,
            model: "llama3.3 (local)",
        },
        premium_price: Price {
            input: 0.0,
            output: 0.0,
            model: "llama3.3 (local)",
        },
    },
    SystemPreset {
        name: "budget",
        label: "Budget ($1-3/mo)",
        description: "DeepSeek V3.2 + Groq fallback. Gemini free embeddings. Best cost/quality ratio.",
        estimated_monthly_cost: "$1-3",
        provider_chain: "deepseek,groq",
        provider_models: &[
            ("deepseek", "deepseek-chat"),
            ("groq", "openai/gpt-oss-120b"),
        ],
        delegation_tier_local: "ollama:llama3.3",
        delegation_tier_cheap: "deepseek:deepseek-chat",
        delegation_tier_standard: "deepseek:deepseek-chat",
        delegation_tier_premium: "groq:openai/gpt-oss-120b",
        embedding_provider: "gemini",
        embedding_model: "gemini-embedding-exp-03-07",
        embedding_base_url: Some("https://generativelanguage.googleapis.com/v1beta/openai"),
        chat_price: Price {
            input: 0.28,
            output: 0.42,
            model: "deepseek-chat (V3.2)",
        },
        embedding_price: (0.0, "gemini-embedding (free tier, 1500 req/day)"),
        cheap_price: Price {
            input: 0.28,
            output: 0.42,
            model: "deepseek-chat",
        },
        premium_price: Price {
            input: 0.15,
            output: 0.6,
            model: "gpt-oss-120b (Groq)",
        },
    },
    SystemPreset {
        name: "balanced",
        label: "Balanced ($5-10/mo)",
        description: "Gemini 3 Flash + DeepSeek fallback. OpenAI embeddings. Good quality, reasonable cost.",
        estimated_monthly_cost: "$5-10",
        provider_chain: "gemini,deepseek",
        provider_models: &[
            ("gemini", "gemini-3-flash-preview"),
            ("deepseek", "deepseek-chat"),
        ],
        delegation_tier_local: "ollama:llama3.3",
        delegation_tier_cheap: "deepseek:deepseek-chat",
        delegation_tier_standard: "deepseek:deepseek-chat",
        delegation_tier_premium: "gemini:gemini-3-flash-preview",
        embedding_provider: "openai",
        embedding_model: "text-embedding-3-small",
        embedding_base_url: None,
        chat_price: Price {
            input: 0.5,
            output: 3.0,
            model: "gemini-3-flash-preview",
        },
        embedding_price: (0.02, "text-embedding-3-small"),
        cheap_price: Price {
            input: 0.28,
            output: 0.42,
            model: "deepseek-chat",
        },
        premium_price: Price {
            input: 0.5,
            output: 3.0,
            model: "gemini-3-flash",
        },
    },
    SystemPreset {
        name: "performance",
        label: "Performance ($15-30/mo)",
        description: "Claude Sonnet 5 + Gemini fallback. Best tool calling and code generation.",
        estimated_monthly_cost: "$15-30",
        provider_chain: "claude,gemini",
        provider_models: &[
            ("claude", "claude-sonnet-5"),
            ("gemini", "gemini-3-flash-preview"),
        ],
        delegation_tier_local: "ollama:llama3.3",
        delegation_tier_cheap: "gemini:gemini-3-flash-preview",
        delegation_tier_standard: "claude:claude-sonnet-5",
        delegation_tier_premium: "claude:claude-sonnet-5",
        embedding_provider: "openai",
        embedding_model: "text-embedding-3-small",
        embedding_base_url: None,
        chat_price: Price {
            input: 3.0,
            output: 15.0,
            model: "claude-sonnet-5",
        },
        embedding_price: (0.02, "text-embedding-3-small"),
        cheap_price: Price {
            input: 0.5,
            output: 3.0,
            model: "gemini-3-flash",
        },
        premium_price: Price {
            input: 3.0,
            output: 15.0,
            model: "claude-sonnet-5",
        },
    },
    SystemPreset {
        name: "premium",
        label: "Premium ($50-100/mo)",
        description: "Claude Opus 5 + GPT-5.2 fallback. Maximum intelligence, no compromises.",
        estimated_monthly_cost: "$50-100",
        provider_chain: "claude,openai,deepseek",
        provider_models: &[
            ("claude", "claude-opus-5"),
            ("openai", "gpt-5.2"),
            ("deepseek", "deepseek-chat"),
        ],
        delegation_tier_local: "ollama:llama3.3",
        delegation_tier_cheap: "deepseek:deepseek-chat",
        delegation_tier_standard: "claude:claude-sonnet-5",
        delegation_tier_premium: "claude:claude-opus-5",
        embedding_provider: "openai",
        embedding_model: "text-embedding-3-small",
        embedding_base_url: None,
        chat_price: Price {
            input: 5.0,
            output: 25.0,
            model: "claude-opus-5",
        },
        embedding_price: (0.02, "text-embedding-3-small"),
        cheap_price: Price {
            input: 0.28,
            output: 0.42,
            model: "deepseek-chat",
        },
        premium_price: Price {
            input: 5.0,
            output: 25.0,
            model: "claude-opus-5",
        },
    },
];

/// Model recommendations by provider, in the order they are listed.
pub static PROVIDER_MODEL_OPTIONS: &[(&str, &[ModelOption])] = &[
    (
        "claude",
        &[
            ModelOption {
                model: "claude-haiku-4-5",
                label: "Haiku 4.5",
                tier: "budget",
                input_per_1m: 1.0,
                output_per_1m: 5.0,
                context_window: "200K",
                notes: "Fastest Claude. Good for simple tasks and delegation.",
            },
            ModelOption {
                model: "claude-sonnet-5",
                label: "Sonnet 5",
                tier: "standard",
                input_per_1m: 3.0,
                output_per_1m: 15.0,
                context_window: "1M",
                notes: "Best balance. Excellent tool calling and code generation.",
            },
            ModelOption {
                model: "claude-opus-5",
                label: "Opus 5",
                tier: "premium",
                input_per_1m: 5.0,
                output_per_1m: 25.0,
                context_window: "1M",
                notes: "Frontier model. Maximum intelligence.",
            },
        ],
    ),
    (
        "openai",
        &[
            ModelOption {
                model: "gpt-4.1-mini",
                label: "GPT-4.1 Mini",
                tier: "budget",
                input_per_1m: 0.4,
                output_per_1m: 1.6,
                context_window: "1M",
                notes: "Fast, cheap. Good for delegation.",
            },
            ModelOption {
                model: "gpt-5.2",
                label: "GPT-5.2",
                tier: "standard",
                input_per_1m: 1.75,
                output_per_1m: 14.0,
                context_window: "128K",
                notes: "Strong reasoning. Good all-rounder.",
            },
            ModelOption {
                model: "gpt-5.4",
                label: "GPT-5.4",
                tier: "premium",
                input_per_1m: 2.5,
                output_per_1m: 15.0,
                context_window: "128K",
                notes: "Latest GPT. Best for complex professional work.",
            },
        ],
    ),
    (
        "deepseek",
        &[
            ModelOption {
                model: "deepseek-chat",
                label: "V3.2 Chat",
                tier: "budget",
                input_per_1m: 0.28,
                output_per_1m: 0.42,
                context_window: "128K",
                notes: "Best budget option. Extremely cheap with strong quality.",
            },
            ModelOption {
                model: "deepseek-reasoner",
                label: "R1 Reasoner",
                tier: "standard",
                input_per_1m: 0.5,
                output_per_1m: 2.18,
                context_window: "128K",
                notes: "Chain-of-thought reasoning. Good for complex analysis.",
            },
        ],
    ),
    (
        "gemini",
        &[
            ModelOption {
                model: "gemini-3-flash-preview",
                label: "Gemini 3 Flash",
                tier: "budget",
                input_per_1m: 0.5,
                output_per_1m: 3.0,
                context_window: "1M",
                notes: "Fast, 1M context. Best free-tier option.",
            },
            ModelOption {
                model: "gemini-2.5-pro",
                label: "Gemini 2.5 Pro",
                tier: "standard",
                input_per_1m: 1.25,
                output_per_1m: 10.0,
                context_window: "1M",
                notes: "Strong coding. Good alternative to Claude.",
            },
            ModelOption {
                model: "gemini-3-pro-preview",
                label: "Gemini 3 Pro",
                tier: "premium",
                input_per_1m: 2.5,
                output_per_1m: 10.0,
                context_window: "1M",
                notes: "Latest Gemini. Multimodal.",
            },
        ],
    ),
    (
        "groq",
        &[
            ModelOption {
                model: "llama-3.1-8b-instant",
                label: "Llama 3.1 8B",
                tier: "budget",
                input_per_1m: 0.05,
                output_per_1m: 0.08,
                context_window: "128K",
                notes: "Fastest inference (800+ t/s). Ultra cheap.",
            },
            ModelOption {
                model: "openai/gpt-oss-120b",
                label: "GPT-OSS 120B",
                tier: "standard",
                input_per_1m: 0.15,
                output_per_1m: 0.6,
                context_window: "128K",
                notes: "Open model, fast Groq inference (500+ t/s).",
            },
            ModelOption {
                model: "moonshotai/kimi-k2",
                label: "Kimi K2",
                tier: "premium",
                input_per_1m: 0.5,
                output_per_1m: 1.5,
                context_window: "128K",
                notes: "Kimi K2 via Groq's fast inference.",
            },
        ],
    ),
    (
        "mistral",
        &[
            ModelOption {
                model: "mistral-small-latest",
                label: "Mistral Small",
                tier: "budget",
                input_per_1m: 0.1,
                output_per_1m: 0.3,
                context_window: "128K",
                notes: "Fast and cheap. Good for simple tasks.",
            },
            ModelOption {
                model: "mistral-large-latest",
                label: "Mistral Large",
                tier: "standard",
                input_per_1m: 2.0,
                output_per_1m: 6.0,
                context_window: "128K",
                notes: "Strong coding. Le Chat alternative.",
            },
        ],
    ),
    (
        "kimi",
        &[ModelOption {
            model: "kimi-for-coding",
            label: "Kimi Coding",
            tier: "standard",
            input_per_1m: 0.6,
            output_per_1m: 3.0,
            context_window: "256K",
            notes: "Specialized for coding. Requires User-Agent.",
        }],
    ),
    (
        "qwen",
        &[
            ModelOption {
                model: "qwen-turbo",
                label: "Qwen Turbo",
                tier: "budget",
                input_per_1m: 0.1,
                output_per_1m: 0.3,
                context_window: "128K",
                notes: "Fast, cheap. DashScope international.",
            },
            ModelOption {
                model: "qwen-max",
                label: "Qwen Max",
                tier: "standard",
                input_per_1m: 0.8,
                output_per_1m: 2.0,
                context_window: "128K",
                notes: "Top Qwen model. Good multilingual.",
            },
        ],
    ),
    (
        "minimax",
        &[
            ModelOption {
                model: "MiniMax-M2.5",
                label: "M2.5",
                tier: "budget",
                input_per_1m: 0.12,
                output_per_1m: 0.99,
                context_window: "196K",
                notes: "Budget reasoning. 80.2% SWE-Bench Verified.",
            },
            ModelOption {
                model: "MiniMax-M2.5-highspeed",
                label: "M2.5 Highspeed",
                tier: "budget",
                input_per_1m: 0.12,
                output_per_1m: 0.99,
                context_window: "196K",
                notes: "Faster M2.5 variant, identical quality.",
            },
            ModelOption {
                model: "MiniMax-M2.7",
                label: "M2.7",
                tier: "standard",
                input_per_1m: 0.3,
                output_per_1m: 1.2,
                context_window: "204K",
                notes: "Latest flagship. Self-evolving, strong agentic.",
            },
            ModelOption {
                model: "MiniMax-M2.7-highspeed",
                label: "M2.7 Highspeed",
                tier: "standard",
                input_per_1m: 0.3,
                output_per_1m: 1.2,
                context_window: "204K",
                notes: "Faster M2.7 variant, identical quality.",
            },
        ],
    ),
    (
        "together",
        &[
            ModelOption {
                model: "meta-llama/Llama-4-Maverick-17B-128E-Instruct-FP8",
                label: "Llama 4 Maverick",
                tier: "budget",
                input_per_1m: 0.27,
                output_per_1m: 0.85,
                context_window: "1M",
                notes: "Open model, 1M context. Good value.",
            },
            ModelOption {
                model: "deepseek-ai/DeepSeek-R1",
                label: "DeepSeek R1 (Together)",
                tier: "standard",
                input_per_1m: 3.0,
                output_per_1m: 7.0,
                context_window: "128K",
                notes: "R1 reasoning via Together. More expensive than direct.",
            },
        ],
    ),
    (
        "fireworks",
        &[ModelOption {
            model: "accounts/fireworks/models/llama4-maverick-instruct-basic",
            label: "Llama 4 Maverick",
            tier: "budget",
            input_per_1m: 0.22,
            output_per_1m: 0.88,
            context_window: "1M",
            notes: "Fast Fireworks inference. Competitive pricing.",
        }],
    ),
    (
        "opencode",
        &[ModelOption {
            model: "qwen3.6-plus",
            label: "Qwen3.6 Plus",
            tier: "standard",
            input_per_1m: 0.6,
            output_per_1m: 3.0,
            context_window: "128K",
            notes: "Zen default. Best for coding via OpenCode.",
        }],
    ),
];

/// `getPreset`: the preset of exactly this name.
pub fn get_preset(name: &str) -> Option<&'static SystemPreset> {
    SYSTEM_PRESETS.iter().find(|p| p.name == name)
}

/// One row of `listPresets()`.
#[derive(Debug, PartialEq)]
pub struct PresetSummary {
    pub name: &'static str,
    pub label: &'static str,
    pub cost: &'static str,
    pub description: &'static str,
}

pub fn list_presets() -> Vec<PresetSummary> {
    SYSTEM_PRESETS
        .iter()
        .map(|p| PresetSummary {
            name: p.name,
            label: p.label,
            cost: p.estimated_monthly_cost,
            description: p.description,
        })
        .collect()
}

/// `getProviderModels`: empty for a name that is no provider.
pub fn get_provider_models(provider: &str) -> &'static [ModelOption] {
    PROVIDER_MODEL_OPTIONS
        .iter()
        .find(|(name, _)| *name == provider)
        .map_or(&[], |(_, models)| models)
}

fn object<const N: usize>(properties: [(&str, Value); N]) -> Value {
    Value::Object(properties.into_iter().collect::<Object>())
}

impl Price {
    fn to_value(&self) -> Value {
        object([
            ("input", Value::Number(self.input)),
            ("output", Value::Number(self.output)),
            ("model", self.model.into()),
        ])
    }
}

impl PresetSummary {
    pub fn to_value(&self) -> Value {
        object([
            ("name", self.name.into()),
            ("label", self.label.into()),
            ("cost", self.cost.into()),
            ("description", self.description.into()),
        ])
    }
}

impl SystemPreset {
    /// The object as the original holds it, keys in its order.
    pub fn to_value(&self) -> Value {
        let models: Object = self
            .provider_models
            .iter()
            .map(|(k, v)| (*k, Value::from(*v)))
            .collect();
        let mut preset: Object = [
            ("name", Value::from(self.name)),
            ("label", self.label.into()),
            ("description", self.description.into()),
            ("estimatedMonthlyCost", self.estimated_monthly_cost.into()),
            ("providerChain", self.provider_chain.into()),
            ("providerModels", Value::Object(models)),
            ("delegationTierLocal", self.delegation_tier_local.into()),
            ("delegationTierCheap", self.delegation_tier_cheap.into()),
            (
                "delegationTierStandard",
                self.delegation_tier_standard.into(),
            ),
            ("delegationTierPremium", self.delegation_tier_premium.into()),
            ("embeddingProvider", self.embedding_provider.into()),
            ("embeddingModel", self.embedding_model.into()),
        ]
        .into_iter()
        .collect();
        if let Some(url) = self.embedding_base_url {
            preset.insert("embeddingBaseUrl", url);
        }
        preset.insert(
            "pricing",
            object([
                ("chat", self.chat_price.to_value()),
                (
                    "embedding",
                    object([
                        ("perMillion", Value::Number(self.embedding_price.0)),
                        ("model", self.embedding_price.1.into()),
                    ]),
                ),
                (
                    "delegation",
                    object([
                        ("cheap", self.cheap_price.to_value()),
                        ("premium", self.premium_price.to_value()),
                    ]),
                ),
            ]),
        );
        Value::Object(preset)
    }
}

impl ModelOption {
    pub fn to_value(&self) -> Value {
        object([
            ("model", self.model.into()),
            ("label", self.label.into()),
            ("tier", self.tier.into()),
            ("inputPer1M", Value::Number(self.input_per_1m)),
            ("outputPer1M", Value::Number(self.output_per_1m)),
            ("contextWindow", self.context_window.into()),
            ("notes", self.notes.into()),
        ])
    }
}
