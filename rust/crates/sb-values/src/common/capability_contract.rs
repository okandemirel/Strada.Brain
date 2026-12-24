//! `common/capability-contract.ts`: types only.

use sb_js::json::Value;

macro_rules! words {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $word:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $word),+
                }
            }
        }
    };
}

words!(CapabilityTier { Production => "production", Beta => "beta", Experimental => "experimental" });
words!(CapabilityStatus { Active => "active", Degraded => "degraded", Inactive => "inactive" });
words!(CapabilityTruth {
    HealthChecked => "health-checked",
    Wired => "wired",
    DeclaredOnly => "declared-only",
});
words!(BootStageId {
    Runtime => "runtime",
    Providers => "providers",
    Knowledge => "knowledge",
    Channel => "channel",
    Ops => "ops",
});
words!(BootStageStatus { Ready => "ready", Degraded => "degraded", Failed => "failed" });
words!(ConfigTier { Core => "core", Advanced => "advanced", Experimental => "experimental" });

#[derive(Clone, Debug, PartialEq)]
pub struct CapabilityDescriptor {
    pub id: String,
    pub name: String,
    pub area: String,
    pub tier: CapabilityTier,
    pub status: CapabilityStatus,
    pub truth: CapabilityTruth,
    pub detail: String,
    pub default_surface: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BootStageReport {
    pub id: BootStageId,
    pub label: String,
    pub status: BootStageStatus,
    pub detail: String,
    pub notices: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoldenPath {
    pub channels: Vec<String>,
    /// Always `balanced`.
    pub recommended_preset: &'static str,
    pub protected_workflows: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BootReport {
    pub generated_at: String,
    pub channel_type: String,
    pub stages: Vec<BootStageReport>,
    pub capabilities: Vec<CapabilityDescriptor>,
    pub golden_path: GoldenPath,
    pub startup_notices: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigCatalogEntry {
    pub key: String,
    pub value: Value,
    pub category: String,
    pub tier: ConfigTier,
    pub description: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfigCatalogSummary {
    pub core: f64,
    pub advanced: f64,
    pub experimental: f64,
}
