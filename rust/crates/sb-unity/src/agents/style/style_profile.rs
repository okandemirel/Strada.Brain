//! `style-profile.ts`: a game's visual identity as a versioned project file.

use std::sync::LazyLock;

use sb_js::json::{self, Object, Value};
use sb_js::{JsString, path, zod};

pub const STYLE_FAMILIES: [&str; 6] = [
    "toon-casual",
    "realistic",
    "pixel",
    "lowpoly",
    "painterly",
    // The document says nothing this vocabulary recognizes.
    "unspecified",
];

pub const RENDER_PIPELINES: [&str; 3] = ["prerendered-frames", "realtime-3d", "sprite-native"];

/// The outline colour a profile gets when the document names none.
pub const DEFAULT_OUTLINE_COLOR: &str = "#000000";

pub const STYLE_FILE: &str = "style.json";

fn colour() -> zod::Schema {
    zod::string().regex("^#[0-9a-f]{6}$", "i")
}

fn scale() -> zod::Schema {
    zod::number().min(0.5)
}

fn defaults(entries: &[(&str, Value)]) -> Value {
    let object: Object = entries.iter().map(|(k, v)| (*k, v.clone())).collect();
    Value::Object(object)
}

/// `styleProfileSchema`.
pub static STYLE_PROFILE_SCHEMA: LazyLock<zod::Schema> = LazyLock::new(|| {
    zod::object([
        ("family", zod::enumeration(STYLE_FAMILIES)),
        ("pipeline", zod::enumeration(RENDER_PIPELINES)),
        (
            "proportions",
            zod::object([
                ("widthScale", scale().max(1.5).default_value(1.0)),
                ("headScale", scale().max(2.0).default_value(1.0)),
            ])
            .default_value(defaults(&[
                ("widthScale", Value::Number(1.0)),
                ("headScale", Value::Number(1.0)),
            ])),
        ),
        ("palette", zod::array(colour()).min(1.0).max(8.0)),
        (
            "outline",
            zod::object([
                ("width", zod::number().min(0.0).max(3.0).default_value(0.0)),
                ("color", colour().default_value(DEFAULT_OUTLINE_COLOR)),
            ])
            .default_value(defaults(&[
                ("width", Value::Number(0.0)),
                ("color", Value::from(DEFAULT_OUTLINE_COLOR)),
            ])),
        ),
        (
            "shading",
            zod::enumeration(["glossy", "flat", "pbr-realistic", "unlit"]),
        ),
        (
            "references",
            zod::array(zod::string()).default_value(Value::Array(Vec::new())),
        ),
        ("notes", zod::string().default_value("")),
    ])
});

#[derive(Clone, Debug, PartialEq)]
pub struct Proportions {
    pub width_scale: f64,
    pub head_scale: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub width: f64,
    pub color: JsString,
}

/// `StyleProfile`.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleProfile {
    pub family: String,
    pub pipeline: String,
    pub proportions: Proportions,
    pub palette: Vec<JsString>,
    pub outline: Outline,
    pub shading: String,
    pub references: Vec<JsString>,
    pub notes: JsString,
}

fn string(value: &Value, key: &str) -> JsString {
    match value.get(key) {
        Some(Value::String(s)) => s.clone(),
        _ => JsString::new(),
    }
}

fn number(value: Option<&Value>, key: &str) -> f64 {
    match value.and_then(|v| v.get(key)) {
        Some(Value::Number(n)) => *n,
        _ => 0.0,
    }
}

fn strings(value: &Value, key: &str) -> Vec<JsString> {
    let items = value.get(key).and_then(Value::as_array);
    items
        .into_iter()
        .flatten()
        .filter_map(|v| match v {
            Value::String(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

impl StyleProfile {
    /// `styleProfileSchema.safeParse(value)`, `None` where it fails.
    #[must_use]
    pub fn parse(value: Value) -> Option<Self> {
        let data = STYLE_PROFILE_SCHEMA.safe_parse(value).ok()?;
        let proportions = data.get("proportions");
        let outline = data.get("outline");
        Some(StyleProfile {
            family: string(&data, "family").to_string_lossy(),
            pipeline: string(&data, "pipeline").to_string_lossy(),
            proportions: Proportions {
                width_scale: number(proportions, "widthScale"),
                head_scale: number(proportions, "headScale"),
            },
            palette: strings(&data, "palette"),
            outline: Outline {
                width: number(outline, "width"),
                color: outline.map(|o| string(o, "color")).unwrap_or_default(),
            },
            shading: string(&data, "shading").to_string_lossy(),
            references: strings(&data, "references"),
            notes: string(&data, "notes"),
        })
    }

    /// The profile as the object the schema makes, its keys in the schema's order.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let list =
            |items: &[JsString]| Value::Array(items.iter().cloned().map(Value::String).collect());
        defaults(&[
            ("family", Value::from(self.family.as_str())),
            ("pipeline", Value::from(self.pipeline.as_str())),
            (
                "proportions",
                defaults(&[
                    ("widthScale", Value::Number(self.proportions.width_scale)),
                    ("headScale", Value::Number(self.proportions.head_scale)),
                ]),
            ),
            ("palette", list(&self.palette)),
            (
                "outline",
                defaults(&[
                    ("width", Value::Number(self.outline.width)),
                    ("color", Value::String(self.outline.color.clone())),
                ]),
            ),
            ("shading", Value::from(self.shading.as_str())),
            ("references", list(&self.references)),
            ("notes", Value::String(self.notes.clone())),
        ])
    }
}

#[must_use]
pub fn style_file_path(project_root: &str) -> String {
    path::join(&[project_root, STYLE_FILE])
}

#[must_use]
pub fn load_style_profile(project_root: &str) -> Option<StyleProfile> {
    let bytes = std::fs::read(style_file_path(project_root)).ok()?;
    StyleProfile::parse(json::parse(&String::from_utf8_lossy(&bytes)).ok()?)
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("{}", .0.message)]
    Json(sb_js::JsError),
    #[error("{0}")]
    Fs(#[from] sb_rt::common::rename::FsError),
}

/// Writes `style.json` over whatever is there.
///
/// # Errors
///
/// What `writeFileSync` throws.
pub fn save_style_profile(project_root: &str, profile: &StyleProfile) -> Result<(), SaveError> {
    let mut text = json::stringify_pretty(&profile.to_value(), "  ").map_err(SaveError::Json)?;
    text.push('\n');
    let file = style_file_path(project_root);
    std::fs::write(&file, text).map_err(|e| {
        SaveError::Fs(sb_rt::common::rename::FsError::new(
            &e,
            &format!("open '{file}'"),
        ))
    })
}

/// The project's own art direction, as words a generator can use.
#[must_use]
pub fn describe_style_for_prompt(profile: &StyleProfile) -> JsString {
    let mut parts: Vec<JsString> = Vec::new();
    let mut say = |s: &str| parts.push(JsString::from(s));
    if profile.family != "unspecified" {
        say(&format!("{} style", profile.family.replace('-', " ")));
    }
    match profile.shading.as_str() {
        "glossy" => say("glossy shading"),
        "flat" => say("flat shading"),
        "unlit" => say("unlit flat colours"),
        "pbr-realistic" => say("realistic materials"),
        _ => {}
    }
    if profile.outline.width > 0.0 {
        say("clear outlines");
    }
    let notes = JsString::from_units(sb_js::trim_units(profile.notes.units()).to_vec());
    if !notes.is_empty() {
        parts.push(notes.slice(0, Some(120)));
    }
    let separator: Vec<u16> = ", ".encode_utf16().collect();
    let parts: Vec<&[u16]> = parts.iter().map(JsString::units).collect();
    JsString::from_units(parts.join(&separator[..]))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FamilyDefaults {
    pub width_scale: f64,
    pub head_scale: f64,
    pub outline_width: f64,
    pub shading: &'static str,
}

/// What a tool uses when the profile omits specifics.
#[must_use]
pub fn family_defaults(family: &str) -> FamilyDefaults {
    let (head_scale, outline_width, shading) = match family {
        // A drawn line and flat cel shading; body shape and finish come from the document.
        "toon-casual" => (1.0, 0.8, "flat"),
        "pixel" => (1.0, 0.0, "unlit"),
        "lowpoly" => (1.05, 0.5, "flat"),
        "painterly" => (1.0, 0.3, "glossy"),
        "realistic" => (1.0, 0.0, "pbr-realistic"),
        // No squash, no outline, no gloss: nothing the document did not ask for.
        _ => (1.0, 0.0, "flat"),
    };
    FamilyDefaults {
        width_scale: 1.0,
        head_scale,
        outline_width,
        shading,
    }
}
