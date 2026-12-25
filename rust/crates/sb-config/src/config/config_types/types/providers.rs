//! Log level, embedding provider and the authentication modes.

config_str_enum!(
    LogLevel {
        Error = "error",
        Warn = "warn",
        Info = "info",
        Debug = "debug",
    }
);
config_str_enum!(
    EmbeddingProvider {
        Auto = "auto",
        Openai = "openai",
        Deepseek = "deepseek",
        Mistral = "mistral",
        Together = "together",
        Fireworks = "fireworks",
        Qwen = "qwen",
        Gemini = "gemini",
        Ollama = "ollama",
    }
);
config_str_enum!(
    OpenAiAuthMode {
        ApiKey = "api-key",
        ChatgptSubscription = "chatgpt-subscription",
    }
);
config_str_enum!(
    AnthropicAuthMode {
        ApiKey = "api-key",
        ClaudeSubscription = "claude-subscription",
    }
);
config_str_enum!(
    Language {
        En = "en",
        Tr = "tr",
        Ja = "ja",
        Ko = "ko",
        Zh = "zh",
        De = "de",
        Es = "es",
        Fr = "fr",
    }
);
