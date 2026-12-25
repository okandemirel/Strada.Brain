//! `agents/autonomy/art-direction.ts`: what a design's art direction asks for, so delivery does
//! not refuse a style the document chose.

use sb_js::{JsError, JsString, len16};

use crate::re::Pattern;

/// Art directions whose own words describe flat, low-colour artwork.
fn flat_art() -> Pattern {
    re!(
        r"\b(?:flat[- ]?(?:shaded|colou?rs?|art|design)|minimalist|geometric|monochrome|silhouette|solid[- ]colou?r|vector art|block colou?r)\b",
        "gi"
    )
}

/// Art directions that ask for the shapes themselves: analytic primitives are the art.
fn primitive_art() -> Pattern {
    re!(
        concat!(
            r"\b(?:voxels?|blocky|cube[- ]based",
            r"|(?:simple|basic|plain|unity|engine)\s+(?:built-in\s+)?primitives?",
            r"|primitive\s+(?:3d\s+)?(?:shapes?|meshes|geometry|solids?|objects?|forms?)",
            r"|(?:simple|basic|plain)\s+(?:3d\s+)?(?:shapes?|solids?|geometry|cubes?|spheres?|box(?:es)?|capsules?|cylinders?)",
            r"|(?:made|built)\s+(?:entirely\s+|only\s+)?(?:of|from|out\s+of)\s+(?:cubes|spheres|primitives))\b"
        ),
        "gi"
    )
}

/// Does the text ASK for this style? A phrase inside a negation asks for the opposite.
fn asks_for(style: Pattern, art_direction: &str) -> Result<bool, JsError> {
    // "Never use flat art", "no flat shading", "avoid minimalist looks".
    let negated_before = re!(
        r"\b(?:no|not|never|avoid|avoids|avoiding|without|anything but|rather than|instead of|replace|replacing)\b[^.;,\n]{0,40}$",
        "i"
    );
    // "Simple cubes are not acceptable", "the basic shapes are placeholders".
    let negated_after = re!(
        r"^[^.;\n]{0,25}\b(?:(?:not|never)\s+(?:be\s+)?(?:acceptable|allowed|used|wanted|final)|placeholders?)\b",
        "i"
    );
    // A phrase that speaks only about the INTERFACE says nothing about the game's artwork.
    let ui_scoped_before = re!(
        r"\b(?:ui|hud|menu|interface|typography|icons?)\b[^.\n]{0,12}$",
        "i"
    );
    let ui_scoped_after = re!(
        r"^[^.\n]{0,12}\b(?:ui|hud|menu|interface|typography|icons?)\b",
        "i"
    );

    let units: Vec<u16> = art_direction.encode_utf16().collect();
    let text = JsString::from_units(units);
    for m in style.all(art_direction)? {
        let at = i64::try_from(m.index).unwrap_or(i64::MAX);
        let length = m.groups.first().and_then(|g| g.as_deref()).map_or(0, len16);
        let end = at + i64::try_from(length).unwrap_or(i64::MAX);
        let before = text.slice((at - 60).max(0), Some(at)).to_string_lossy();
        let after = text.slice(end, Some(end + 45)).to_string_lossy();
        if negated_before.test(&before)? || negated_after.test(&after)? {
            continue;
        }
        if ui_scoped_before.test(&before)? || ui_scoped_after.test(&after)? {
            continue;
        }
        return Ok(true);
    }
    Ok(false)
}

/// "minimal UI" alone does not describe the game's artwork, so the bare word "minimal" is not
/// listed.
pub fn asks_for_flat_art(art_direction: &str) -> Result<bool, JsError> {
    asks_for(flat_art(), art_direction)
}

pub fn asks_for_primitive_art(art_direction: &str) -> Result<bool, JsError> {
    asks_for(primitive_art(), art_direction)
}
