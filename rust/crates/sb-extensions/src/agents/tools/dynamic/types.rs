//! `agents/tools/dynamic/types.ts`: the shape a model-authored skill is created from.

use sb_js::JsString;
use sb_js::json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct DynamicSkillSpec {
    /// Skill name (used as directory name).
    pub name: JsString,
    /// Semantic version string.
    pub version: JsString,
    /// Human-readable description.
    pub description: JsString,
    /// SKILL.md body content (markdown).
    pub content: JsString,
    /// Selection: `always` injects the body into every prompt; `on-mention` (default) only when
    /// named or triggered.
    pub inject: Option<&'static str>,
    /// Words in a task that pull this skill in.
    pub triggers: Option<Vec<JsString>>,
    /// Optional author attribution, as the caller gave it: nothing checks that it is text.
    pub author: Option<Value>,
    /// Optional capability tags, as the caller gave them.
    pub capabilities: Option<Value>,
}
