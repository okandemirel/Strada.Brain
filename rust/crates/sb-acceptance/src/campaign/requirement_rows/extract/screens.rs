//! Screens, read from their headings.

use sb_js::{JsError, JsString};

use super::Candidate;
use crate::campaign::gdd_scope::normalize_heading;
use crate::campaign::requirement_rows::document::{Document, LineKind, section_at, verbatim};
use crate::campaign::requirement_rows::text::lossy;
use crate::campaign::scope_types::RequirementKind;

/// A heading naming a group of screens; its children are the screens.
fn screen_group(text: &str) -> Result<bool, JsError> {
    re!(
        r"^(?:(?:ui|game|menu)\s+)?(?:screens?|menus?|popups?)(?:\s+(?:specifications?|specs?|list|definitions?|catalog(?:ue)?|inventory))?$|^(?:ekranlar|menüler|bildschirme|pantallas|écrans)$",
        "iu"
    )
    .test(text)
}

fn screen_word(text: &str) -> Result<bool, JsError> {
    re!(
        r"^(?:screens?|popups?|pop-?ups?|menus?|hud|dialog(?:ue)?s?|overlays?|ekran\p{L}*|menü\p{L}*|bildschirm\p{L}*|dialog|pantallas?|menú|écrans?)$",
        "iu"
    )
    .test(text)
}

/// A noun that names a view of the screens rather than one screen.
fn container_word(text: &str) -> Result<bool, JsError> {
    re!(
        r"^(?:map|flow|specifications?|specs?|list|listing|overview|inventory|design|principles|harita\p{L}*|akış\p{L}*|liste\p{L}*|übersicht|mapa|flujo|lista|listado|carte|flux)$",
        "iu"
    )
    .test(text)
}

/// A screen word in the plural.
fn screen_word_plural(text: &str) -> Result<bool, JsError> {
    re!(
        r"^(?:screens|popups|pop-?ups|menus|dialog(?:ue)?s|overlays|ekranlar\p{L}*|menüler\p{L}*|bildschirme\p{L}*|pantallas|menús|écrans)$",
        "iu"
    )
    .test(text)
}

/// German writes a screen as one compound word.
fn screen_compound(text: &str) -> Result<bool, JsError> {
    re!(r"^\p{L}{3,}(?:bildschirm|menü)$", "iu").test(text)
}

/// A heading about the screens rather than one of them. The head noun decides.
fn is_screen_container(words: &[&str]) -> Result<bool, JsError> {
    if words.len() < 2 {
        return Ok(false);
    }
    let first = words[0];
    let last = words[words.len() - 1];
    if screen_word(first)? && container_word(last)? {
        return Ok(true);
    }
    if !container_word(first)? {
        return Ok(false);
    }
    for word in &words[1..] {
        if screen_word_plural(word)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_screen_title(title: &[u16], parent: Option<&JsString>) -> Result<bool, JsError> {
    let bare = re!(r"\([^)]*\)", "g").replace_u(title, " ")?;
    let plain = normalize_heading(&lossy(&bare))?;
    if plain.is_empty() {
        return Ok(false);
    }
    let words: Vec<&str> = plain.split(' ').collect();
    if screen_group(&plain)? || is_screen_container(&words)? {
        return Ok(false);
    }
    // A child of a screen group is a screen, whatever the game calls it.
    if let Some(parent) = parent
        && screen_group(&normalize_heading(&parent.to_string_lossy())?)?
    {
        return Ok(true);
    }
    if words.len() < 2 {
        return screen_compound(&plain);
    }
    Ok(screen_word(words[0])? || screen_word(words[words.len() - 1])?)
}

pub(in crate::campaign::requirement_rows) fn screen_rows(
    doc: &Document,
) -> Result<Vec<Candidate>, JsError> {
    let mut out = Vec::new();
    for line in &doc.lines {
        let Some(heading) = line
            .heading
            .as_ref()
            .filter(|_| line.kind == LineKind::Heading)
        else {
            continue;
        };
        let here = section_at(doc, line.start);
        if here.apparatus || here.path.last() != Some(&heading.title) {
            continue;
        }
        let parent = here
            .path
            .len()
            .checked_sub(2)
            .and_then(|i| here.path.get(i));
        if !is_screen_title(heading.title.units(), parent)? {
            continue;
        }
        let start = line.start + heading.title_at;
        let end = start + heading.title.len();
        out.push(Candidate {
            kind: Some(RequirementKind::Screen),
            ..Candidate::plain(verbatim(doc, start, end), start, end)
        });
    }
    Ok(out)
}
