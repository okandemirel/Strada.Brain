/**
 * What a design's art direction asks for, so delivery does not refuse a style
 * the document chose.
 */

/** Art directions whose own words describe flat, low-colour artwork. */
const FLAT_ART_IS_THE_STYLE = /\b(?:flat[- ]?(?:shaded|colou?rs?|art|design)|minimalist|geometric|monochrome|silhouette|solid[- ]colou?r|vector art|block colou?r)\b/gi;

/** Art directions that ask for the shapes themselves: analytic primitives are the art. */
const PRIMITIVE_ART_IS_THE_STYLE = new RegExp(
  "\\b(?:voxels?|blocky|cube[- ]based"
    + "|(?:simple|basic|plain|unity|engine)\\s+(?:built-in\\s+)?primitives?"
    + "|primitive\\s+(?:3d\\s+)?(?:shapes?|meshes|geometry|solids?|objects?|forms?)"
    + "|(?:simple|basic|plain)\\s+(?:3d\\s+)?(?:shapes?|solids?|geometry|cubes?|spheres?|box(?:es)?|capsules?|cylinders?)"
    + "|(?:made|built)\\s+(?:entirely\\s+|only\\s+)?(?:of|from|out\\s+of)\\s+(?:cubes|spheres|primitives))\\b",
  "gi",
);

/** "Never use flat art", "no flat shading", "avoid minimalist looks". */
const NEGATED_BEFORE = /\b(?:no|not|never|avoid|avoids|avoiding|without|anything but|rather than|instead of|replace|replacing)\b[^.;,\n]{0,40}$/i;
/** "Simple cubes are not acceptable", "the basic shapes are placeholders". */
const NEGATED_AFTER = /^[^.;\n]{0,25}\b(?:(?:not|never)\s+(?:be\s+)?(?:acceptable|allowed|used|wanted|final)|placeholders?)\b/i;
/**
 * A phrase that speaks only about the INTERFACE says nothing about the
 * game's artwork: "minimalist UI over richly painted character art" exempted
 * placeholder character art (Codex 2026-09-11 D#25).
 */
const UI_SCOPED_BEFORE = /\b(?:ui|hud|menu|interface|typography|icons?)\b[^.\n]{0,12}$/i;
const UI_SCOPED_AFTER = /^[^.\n]{0,12}\b(?:ui|hud|menu|interface|typography|icons?)\b/i;

/**
 * Does the text ASK for this style? A phrase inside a negation asks for the
 * opposite, and "Never use flat art" used to grant the exemption
 * (Codex 2026-09-11 C#18).
 */
function asksFor(style: RegExp, artDirection: string): boolean {
  for (const m of artDirection.matchAll(style)) {
    const at = m.index ?? 0;
    const before = artDirection.slice(Math.max(0, at - 60), at);
    const after = artDirection.slice(at + m[0].length, at + m[0].length + 45);
    if (NEGATED_BEFORE.test(before) || NEGATED_AFTER.test(after)) continue;
    if (UI_SCOPED_BEFORE.test(before) || UI_SCOPED_AFTER.test(after)) continue;
    return true;
  }
  return false;
}

/** "minimal UI" alone does not describe the game's artwork, so the bare word "minimal" is not listed. */
export function asksForFlatArt(artDirection: string): boolean {
  return asksFor(FLAT_ART_IS_THE_STYLE, artDirection);
}

export function asksForPrimitiveArt(artDirection: string): boolean {
  return asksFor(PRIMITIVE_ART_IS_THE_STYLE, artDirection);
}
