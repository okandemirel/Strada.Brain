//! The style of a prerender run and the one-shot editor script that renders it.

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::jsre::RegExp;
use sb_js::number::{number_to_string, parse_int, to_fixed, to_number};

use crate::agents::tools::unity::tool_input::{js, text_of, thrown};

/// What [`resolve_prerender_style`] gives: every field answered.
#[derive(Clone, Debug, PartialEq)]
pub struct PrerenderStyle {
    /// Body colour (hex), from the style profile, never invented.
    pub body_color: JsString,
    /// The profile's shading, which decides the material's gloss and metalness.
    pub shading: JsString,
    /// Root scale `[x, y, z]` from the requested body-width factor.
    pub width_scale: [f64; 3],
    /// Head-bone scale multiplier.
    pub head_scale: f64,
    /// Outline width factor (0 disables the outline).
    pub outline_width: f64,
    /// Outline colour (hex).
    pub outline_color: JsString,
}

/// The explicit input of a run; a number is `NaN` when absent.
#[derive(Clone, Debug)]
pub struct StyleInput {
    pub outline_width: f64,
    pub width_scale: f64,
    pub head_scale: f64,
    pub body_color: Option<Value>,
    pub outline_color: Option<Value>,
}

impl Default for StyleInput {
    fn default() -> Self {
        Self {
            outline_width: f64::NAN,
            width_scale: f64::NAN,
            head_scale: f64::NAN,
            body_color: None,
            outline_color: None,
        }
    }
}

/// What the project's style profile answers.
#[derive(Clone, Debug, Default)]
pub struct StyleDefaults {
    pub body_color: Option<JsString>,
    pub outline_width: Option<f64>,
    pub outline_color: Option<JsString>,
    pub width_scale: Option<f64>,
    pub head_scale: Option<f64>,
    pub shading: Option<JsString>,
}

/// `/^#?([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex)`, the channels in 0-1.
fn channels(hex: &[u16]) -> Result<Option<[f64; 3]>, AppError> {
    let mut re =
        RegExp::from_str(r"^#?([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$", "i").map_err(thrown)?;
    Ok(re.try_exec(hex).map_err(thrown)?.map(|found| {
        [1, 2, 3].map(|i| {
            let pair = String::from_utf16_lossy(found.group(hex, i).unwrap_or_default());
            parse_int(&pair, 16) / 255.0
        })
    }))
}

fn fixed(n: f64, digits: u32) -> Result<String, AppError> {
    to_fixed(n, digits).map_err(thrown)
}

fn hex_to_rgb(hex: Option<&JsString>, fallback: [f64; 3]) -> Result<String, AppError> {
    let found = match hex.filter(|h| !h.units().is_empty()) {
        Some(hex) => channels(sb_js::trim_units(hex.units()))?,
        None => None,
    };
    Ok(match found {
        Some([r, g, b]) => format!("{}F, {}F, {}F", fixed(r, 3)?, fixed(g, 3)?, fixed(b, 3)?),
        None => {
            let [r, g, b] = fallback.map(number_to_string);
            format!("{r}F, {g}F, {b}F")
        }
    })
}

/// `r,g,b` in 0-1 for a shader property literal; `fallback` when the hex is unreadable.
fn hex_to_shader_rgb(hex: &JsString, fallback: [f64; 3]) -> Result<String, AppError> {
    let rgb = channels(sb_js::trim_units(hex.units()))?.unwrap_or(fallback);
    let mut out = Vec::with_capacity(3);
    for v in rgb {
        out.push(number_to_string(to_number(&fixed(v, 3)?)));
    }
    Ok(out.join(","))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    pub glossiness: f64,
    pub metallic: f64,
}

/// Gloss and metalness per shading family; unknown shading is matte.
#[must_use]
pub fn material_for_shading(shading: Option<&JsString>) -> Material {
    let shading = shading.map(|s| sb_js::to_lower_case(&s.to_string_lossy()));
    let (glossiness, metallic) = match shading.as_deref() {
        Some("glossy") => (0.82, 0.0),
        Some("pbr-realistic") => (0.5, 0.1),
        Some("unlit") => (0.0, 0.0),
        _ => (0.1, 0.0),
    };
    Material {
        glossiness,
        metallic,
    }
}

/// `Math.min(high, Math.max(low, value))` of a finite value.
fn clamp(value: f64, low: f64, high: f64) -> f64 {
    value.max(low).min(high)
}

/// The style a run uses: explicit input, then the project's own derived profile, then
/// neutral. Neutral means neutral: no outline, no squash, flat shading.
pub fn resolve_prerender_style(
    input: &StyleInput,
    profile: &StyleDefaults,
) -> Result<PrerenderStyle, AppError> {
    let body_color = match &input.body_color {
        Some(value) => text_of(value)?,
        None => profile.body_color.clone().unwrap_or_else(|| js("#9aa0a6")),
    };
    let outline_width = if input.outline_width.is_finite() {
        clamp(input.outline_width, 0.0, 3.0)
    } else {
        profile.outline_width.unwrap_or(0.0)
    };
    let p = if input.width_scale.is_finite() {
        clamp(input.width_scale, 0.5, 1.5)
    } else {
        profile.width_scale.unwrap_or(1.0)
    };
    // `Math.max` and `Math.min` keep a `NaN` of the profile's.
    let squash = 1.0 / (p * p);
    let y = if squash.is_nan() {
        squash
    } else {
        to_number(&fixed(clamp(squash, 0.5, 1.5), 3)?)
    };
    let outline_color = match &input.outline_color {
        Some(value) => text_of(value)?,
        None => profile
            .outline_color
            .clone()
            .unwrap_or_else(|| js("#000000")),
    };
    let head_scale = if input.head_scale.is_finite() {
        clamp(input.head_scale, 0.5, 2.0)
    } else {
        profile.head_scale.unwrap_or(1.0)
    };
    Ok(PrerenderStyle {
        body_color,
        outline_width,
        width_scale: [p, y, p],
        outline_color,
        head_scale,
        shading: profile.shading.clone().unwrap_or_else(|| js("flat")),
    })
}

/// `buildRenderScript(style)`.
pub fn build_render_script(style: &PrerenderStyle) -> Result<String, AppError> {
    let neutral = [0.6, 0.63, 0.65];
    let body = hex_to_rgb(None, neutral)?;
    let custom_body = if style.body_color.units().is_empty() {
        body
    } else {
        hex_to_rgb(Some(&style.body_color), neutral)?
    };
    let material = material_for_shading(Some(&style.shading));
    let outline_rgb = hex_to_shader_rgb(&style.outline_color, [0.0, 0.0, 0.0])?;
    let [wx, wy, wz] = style.width_scale;
    let values = [
        fixed(wx, 2)?,
        fixed(wy, 2)?,
        fixed(wz, 2)?,
        fixed(style.head_scale, 2)?,
        outline_rgb,
        fixed(style.outline_width, 1)?,
        if material.glossiness == 0.0 {
            "\"Unlit/Color\"".to_owned()
        } else {
            "\"Standard\"".to_owned()
        },
        custom_body,
        number_to_string(material.glossiness),
        number_to_string(material.metallic),
        (style.outline_width > 0.0).to_string(),
    ];
    let mut script = include_str!("render.cs.txt").to_owned();
    for (i, value) in values.iter().enumerate() {
        script = script.replace(&format!("{{{{{i}}}}}"), value);
    }
    Ok(script)
}
