//! `common/constants.ts`.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FileLimits {
    pub max_file_size: f64,
    pub max_lines: f64,
    pub default_lines: f64,
    pub max_write_size: f64,
}

pub const FILE_LIMITS: FileLimits = FileLimits {
    max_file_size: 512.0 * 1024.0,
    max_lines: 2000.0,
    default_lines: 2000.0,
    max_write_size: 1024.0 * 1024.0,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SessionConfig {
    pub max_sessions: f64,
    pub default_timeout_ms: f64,
    pub max_messages: f64,
    pub cleanup_interval_ms: f64,
}

pub const SESSION_CONFIG: SessionConfig = SessionConfig {
    max_sessions: 100.0,
    default_timeout_ms: 60.0 * 60.0 * 1000.0,
    max_messages: 40.0,
    cleanup_interval_ms: 30.0 * 60.0 * 1000.0,
};

pub const SESSION_CLEANUP_INTERVAL_MS: f64 = SESSION_CONFIG.cleanup_interval_ms;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RateLimits {
    pub messages_per_minute: f64,
    pub messages_per_hour: f64,
    pub tokens_per_day: f64,
    pub daily_budget_usd: f64,
    pub monthly_budget_usd: f64,
}

pub const DEFAULT_RATE_LIMITS: RateLimits = RateLimits {
    messages_per_minute: 0.0,
    messages_per_hour: 0.0,
    tokens_per_day: 500_000.0,
    daily_budget_usd: 5.0,
    monthly_budget_usd: 100.0,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EmbeddingPreset {
    pub supported: bool,
    pub model: &'static str,
    pub dimensions: f64,
    pub max_batch_size: f64,
    pub max_input_tokens: f64,
    /// Matryoshka-supported output dimensions (empty = fixed only).
    pub supported_dimensions: &'static [f64],
    pub label: &'static str,
}

/// Embedding presets for all known providers, in the original's order.
pub const EMBEDDING_PRESETS: [(&str, EmbeddingPreset); 12] = [
    (
        "openai",
        EmbeddingPreset {
            supported: true,
            model: "text-embedding-3-small",
            dimensions: 1536.0,
            max_batch_size: 100.0,
            max_input_tokens: 8191.0,
            supported_dimensions: &[512.0, 1536.0],
            label: "OpenAI",
        },
    ),
    (
        "deepseek",
        EmbeddingPreset {
            supported: false,
            model: "",
            dimensions: 0.0,
            max_batch_size: 0.0,
            max_input_tokens: 0.0,
            supported_dimensions: &[],
            label: "DeepSeek",
        },
    ),
    (
        "mistral",
        EmbeddingPreset {
            supported: true,
            model: "mistral-embed",
            dimensions: 1024.0,
            max_batch_size: 100.0,
            max_input_tokens: 8192.0,
            supported_dimensions: &[],
            label: "Mistral",
        },
    ),
    (
        "together",
        EmbeddingPreset {
            supported: true,
            model: "togethercomputer/m2-bert-80M-8k-retrieval",
            dimensions: 768.0,
            max_batch_size: 100.0,
            max_input_tokens: 8192.0,
            supported_dimensions: &[],
            label: "Together AI",
        },
    ),
    (
        "fireworks",
        EmbeddingPreset {
            supported: true,
            model: "nomic-ai/nomic-embed-text-v1.5",
            dimensions: 768.0,
            max_batch_size: 100.0,
            max_input_tokens: 8192.0,
            supported_dimensions: &[],
            label: "Fireworks AI",
        },
    ),
    (
        "qwen",
        EmbeddingPreset {
            supported: true,
            model: "text-embedding-v3",
            dimensions: 1024.0,
            max_batch_size: 100.0,
            max_input_tokens: 8192.0,
            supported_dimensions: &[],
            label: "Qwen",
        },
    ),
    (
        "gemini",
        EmbeddingPreset {
            supported: true,
            model: "gemini-embedding-2-preview",
            dimensions: 3072.0,
            max_batch_size: 100.0,
            max_input_tokens: 8192.0,
            supported_dimensions: &[256.0, 512.0, 768.0, 1536.0, 3072.0],
            label: "Gemini",
        },
    ),
    (
        "claude",
        EmbeddingPreset {
            supported: false,
            model: "",
            dimensions: 0.0,
            max_batch_size: 0.0,
            max_input_tokens: 0.0,
            supported_dimensions: &[],
            label: "Claude",
        },
    ),
    (
        "kimi",
        EmbeddingPreset {
            supported: false,
            model: "",
            dimensions: 0.0,
            max_batch_size: 0.0,
            max_input_tokens: 0.0,
            supported_dimensions: &[],
            label: "Kimi",
        },
    ),
    (
        "minimax",
        EmbeddingPreset {
            supported: false,
            model: "",
            dimensions: 0.0,
            max_batch_size: 0.0,
            max_input_tokens: 0.0,
            supported_dimensions: &[],
            label: "MiniMax",
        },
    ),
    (
        "groq",
        EmbeddingPreset {
            supported: false,
            model: "",
            dimensions: 0.0,
            max_batch_size: 0.0,
            max_input_tokens: 0.0,
            supported_dimensions: &[],
            label: "Groq",
        },
    ),
    (
        "ollama",
        EmbeddingPreset {
            supported: true,
            model: "nomic-embed-text",
            dimensions: 768.0,
            max_batch_size: 100.0,
            max_input_tokens: 8192.0,
            supported_dimensions: &[],
            label: "Ollama",
        },
    ),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LearningDefaults {
    pub enabled: bool,
    pub batch_size: f64,
    pub detection_interval_ms: f64,
    pub evolution_interval_ms: f64,
    pub min_confidence_for_creation: f64,
    pub max_instincts: f64,
}

pub const LEARNING_DEFAULTS: LearningDefaults = LearningDefaults {
    enabled: true,
    batch_size: 10.0,
    detection_interval_ms: 5.0 * 60.0 * 1000.0,
    evolution_interval_ms: 60.0 * 60.0 * 1000.0,
    min_confidence_for_creation: 0.4,
    max_instincts: 1000.0,
};

/// Write operations that require confirmation, in the set's order.
pub const WRITE_OPERATIONS: [&str; 18] = [
    "file_write",
    "file_edit",
    "file_delete",
    "file_rename",
    "file_delete_directory",
    "shell_exec",
    "git_commit",
    "git_push",
    "git_stash",
    "git_branch",
    "vault_init",
    "vault_sync",
    "vault_write_note",
    "obsidian_append",
    "strada_create_module",
    "strada_create_component",
    "strada_create_mediator",
    "strada_create_system",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportedChannelType {
    Web,
    Telegram,
    Discord,
    Cli,
    Slack,
    Teams,
}

impl SupportedChannelType {
    pub fn as_str(self) -> &'static str {
        match self {
            SupportedChannelType::Web => "web",
            SupportedChannelType::Telegram => "telegram",
            SupportedChannelType::Discord => "discord",
            SupportedChannelType::Cli => "cli",
            SupportedChannelType::Slack => "slack",
            SupportedChannelType::Teams => "teams",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        CHANNEL_DEFAULTS
            .supported_types
            .iter()
            .copied()
            .find(|c| c.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ChannelDefaults {
    pub default_type: SupportedChannelType,
    pub supported_types: [SupportedChannelType; 6],
}

pub const CHANNEL_DEFAULTS: ChannelDefaults = ChannelDefaults {
    default_type: SupportedChannelType::Web,
    supported_types: [
        SupportedChannelType::Web,
        SupportedChannelType::Telegram,
        SupportedChannelType::Discord,
        SupportedChannelType::Cli,
        SupportedChannelType::Slack,
        SupportedChannelType::Teams,
    ],
};
