//! What a boot clause asks for that nobody measures.

use sb_js::{JsError, to_lower_case};

const SCREEN: &str = r"home|main\s+menu|menu|title|lobby|dashboard|start\s+screen|first\s+screen|gameplay|playable|interactive|first\s+level|game\s+screen";
const APPEARS: &str = r"appears?|is\s+shown|shows|is\s+visible|is\s+ready|is\s+usable|is\s+interactive|loads?|opens?|renders?|comes?\s+up";

/// A phrase naming the unmeasured part of a boot clause, or nothing when the clause asks only
/// about what was measured. Generic wording only.
pub fn boot_clause_asks_beyond_services(
    text: &str,
    medium: &str,
) -> Result<Option<String>, JsError> {
    let t = to_lower_case(text);
    let t = t.as_str();
    let mut missing: Vec<&str> = Vec::new();
    // A SCREEN, not a service registry: the clause's destination, or the thing that has to APPEAR.
    if re!(
        &format!(
            r"\b(?:to|until|into|reach(?:es|ing)?|before)\s+(?:the\s+|a\s+|its\s+)?(?:{SCREEN})"
        ),
        ""
    )
    .test(t)?
        || re!(
            &format!(r"\b(?:{SCREEN})\b[^.;]{{0,30}}?\b(?:{APPEARS})\b"),
            ""
        )
        .test(t)?
    {
        missing.push("the time to a screen the player can use");
    }
    // A COLD START is the player's own launch.
    if re!(
        r"\bcold\s*(?:start|boot|launch)|from\s+(?:a\s+)?cold\b|first\s+launch|fresh\s+install",
        ""
    )
    .test(t)?
        && medium != "player"
    {
        missing.push("a cold start, which the editor's scene load is not");
    }
    // A DEVICE CLASS. The platform a player was built FOR is not the hardware it was measured ON.
    if re!(
        r"\b(?:mid|low|high)[-\s]?(?:range|tier|end|spec|device|phone|handset|hardware)\b",
        ""
    )
    .test(t)?
        || re!(r"\b(?:budget|entry[-\s]level|flagship)\b", "").test(t)?
        || re!(
            r"\bon\s+(?:a|an|the)?\s*[a-z0-9 ]{0,20}(?:phone|device|handset|tablet|console)\b",
            ""
        )
        .test(t)?
    {
        missing.push("a class of device nothing here establishes");
    }
    Ok((!missing.is_empty()).then(|| missing.join(" and ")))
}
