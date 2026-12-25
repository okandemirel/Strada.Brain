//! `skills/types.ts`.

use sb_js::JsString;
use sb_js::json::Object;

use crate::open_union::open_union;
use crate::str_union::str_union;

/// What a skill's frontmatter says it needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkillRequirements {
    /// Binaries that must be in PATH.
    pub bins: Option<Vec<String>>,
    pub env: Option<Vec<String>>,
    /// Dot-path config keys.
    pub config: Option<Vec<String>>,
    /// Other skills, by name.
    pub skills: Option<Vec<String>>,
}

open_union!(
    /// When a skill's body goes into the system prompt; "on-mention" by default.
    SkillInject {
        Always = "always",
        OnMention = "on-mention",
    }
);

/// The manifest of a SKILL.md frontmatter block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkillManifest {
    pub name: String,
    pub version: String,
    pub description: JsString,
    pub author: Option<JsString>,
    pub homepage: Option<String>,
    pub requires: Option<SkillRequirements>,
    pub capabilities: Option<Vec<String>>,
    pub inject: Option<SkillInject>,
    /// Words that make the body relevant, whatever their case.
    pub triggers: Option<Vec<JsString>>,
    /// The frontmatter object the manifest was read from.
    pub read_from: Object,
}

str_union!(SkillStatus {
    Active = "active",
    Disabled = "disabled",
    Gated = "gated",
    Error = "error",
    Incomplete = "incomplete",
    Untrusted = "untrusted",
});

str_union!(SkillTier {
    Workspace = "workspace",
    Managed = "managed",
    Bundled = "bundled",
    Extra = "extra",
});

#[derive(Clone, Debug, PartialEq)]
pub struct SkillEntry {
    pub manifest: SkillManifest,
    pub status: SkillStatus,
    pub tier: SkillTier,
    pub path: String,
    /// Why it cannot activate, or which requirement was never measured.
    pub gate_reason: Option<JsString>,
    /// Why the body of an `inject: always` skill is not put into every prompt.
    pub inject_withheld: Option<JsString>,
    /// The markdown body of SKILL.md.
    pub body: Option<JsString>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RegistryEntry {
    pub repo: String,
    pub description: JsString,
    pub tags: Vec<String>,
    pub version: String,
    pub tag: Option<String>,
    pub author: Option<JsString>,
    pub read_from: Object,
}

/// The remote registry's JSON.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkillRegistry {
    pub version: f64,
    /// Name to entry, in the file's order.
    pub skills: Vec<(String, RegistryEntry)>,
    pub read_from: Object,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkillConfigEntry {
    pub enabled: bool,
    /// Name to value.
    pub env: Option<Object>,
    pub config: Option<Object>,
    pub read_from: Object,
}

/// Per-skill user configuration.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkillConfig {
    /// Never persisted: why an existing file could not be read.
    pub unreadable: Option<JsString>,
    /// Name to entry, in the file's order.
    pub entries: Vec<(String, SkillConfigEntry)>,
    pub read_from: Object,
}
