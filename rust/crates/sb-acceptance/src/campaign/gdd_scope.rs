//! `campaign/gdd-scope.ts`: the design document's measured scope, what the ladder has to cover and
//! how big it should be. Deterministic, no model, nothing game-specific.

use sb_js::{JsError, last_index_of16, len16, to_lower_case, trim};
use sb_verify::agents::autonomy::spec_scope::extract_scheduled_elements;

use crate::campaign::gdd_claims::{ClaimKind, extract_numeric_claims};
use crate::re::{Pattern, group};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GddAsks {
    pub audio: bool,
    pub save: bool,
    pub onboarding: bool,
    pub settings: bool,
    pub performance: bool,
    pub build: bool,
    pub ui: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GddScope {
    /// Section headings a plan must account for, in document order (trivial ones removed).
    pub headings: Vec<String>,
    pub elements: usize,
    pub levels: Option<f64>,
    pub screens: usize,
    pub asks: GddAsks,
    pub min_milestones: f64,
    pub max_milestones: f64,
}

/// Headings that are document apparatus, never work. One flat list of terms, joined generically.
const APPARATUS_TERMS: [&str; 32] = [
    "about this document",
    "acknowledg(?:e)?ments",
    r"appendix(?:\s+[a-z0-9])?",
    "approvals?",
    "bibliography",
    "change ?log",
    "comparable titles",
    "competitive analysis",
    "competitor titles",
    "confidentiality",
    "contents",
    "conventions",
    "copyright",
    "credits",
    "disclaimer",
    "document (?:control|conventions|history)",
    "executive summary",
    "glossary",
    "index",
    "introduction",
    "legal",
    "market (?:analysis|position(?:ing)?)",
    "overview of this document",
    "purpose(?: of this document)?",
    "reference titles",
    "references",
    "(?:revision|version) history",
    "scope",
    "sign off",
    "summary",
    "table of contents",
    "terminology",
];

fn trivial_source() -> String {
    let terms = APPARATUS_TERMS.join("|");
    format!(r"^(?:{terms})(?:\s+(?:and\s+)?(?:{terms}))*$")
}

fn trivial_heading_re() -> Pattern {
    re!(&trivial_source(), "i")
}

/// `TRIVIAL_HEADING_RE.test(text)`.
pub fn is_trivial_heading(text: &str) -> Result<bool, JsError> {
    trivial_heading_re().test(text)
}

/// A section ASKING for something: an imperative or an obligation.
fn work_demand_re() -> Pattern {
    re!(
        r"(?:^|[.:;!?]\s+|\bmust\s+|\bshall\s+|\bshould\s+|\bwill\s+)(?:build|implement|create|add|wire|bind|author|code|write|render|animate|spawn|show|display|present|play|unlock|award|grant|trigger|ship|support)\b",
        "i"
    )
}

/// `WORK_DEMAND_RE.test(line)`.
pub fn demands_work(line: &str) -> Result<bool, JsError> {
    work_demand_re().test(line)
}

fn heading_re() -> Pattern {
    re!(r"^\s{0,3}(#{1,3})\s+(.+?)\s*#*\s*$", "")
}

/// "3. Core Loop", "III. Art" as plain-text section lines (converted documents). ANY capital opens
/// one.
fn numbered_heading_re() -> Pattern {
    re!(
        r"^\s{0,3}(?:\d{1,2}(?:\.\d{1,2}){0,2}\.?|[IVX]{1,4}\.)\s+(\p{Lu}[^\n]{2,70})$",
        "u"
    )
}

fn section_number_re() -> Pattern {
    re!(r"^\s*(\d{1,3}(?:\.\d{1,3})*)\.?(?=\s)", "")
}

/// Does the body under this heading ask for work, whatever the heading is called?
pub fn section_asks_for_work(lines: &[&str], heading_index: usize) -> Result<bool, JsError> {
    for line in lines.iter().skip(heading_index + 1).take(12) {
        if heading_re().test(line)? || numbered_heading_re().test(line)? {
            break; // the next section
        }
        if demands_work(line)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadingLine {
    /// The heading as the document spells it, its number removed.
    pub title: String,
    /// "3.2" for "3.2 Scoring" or "## 3.2 Scoring"; absent for an unnumbered heading.
    pub number: Option<String>,
    /// Nesting depth.
    pub level: usize,
    /// Where the title starts in the line, in UTF-16 units.
    pub title_at: usize,
}

/// The heading on one line, read by the same rules `extract_headings` uses.
pub fn parse_heading_line(line: &str) -> Result<Option<HeadingLine>, JsError> {
    let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
    if let Some(markdown) = heading_re().exec(line)? {
        let raw = group(&markdown, 2).unwrap_or_default();
        let numbered = section_number_re().exec(&raw)?;
        let (title, number) = match numbered {
            None => (raw.clone(), None),
            Some(n) => {
                let whole = group(&n, 0).unwrap_or_default();
                let rest = raw.strip_prefix(&whole).unwrap_or_default();
                (trim(rest).to_owned(), group(&n, 1))
            }
        };
        let line_units = units(line);
        let raw_units = units(&raw);
        let raw_at = sb_js::JsString::from_units(line_units)
            .index_of(&sb_js::JsString::from_units(raw_units.clone()), 0)
            .unwrap_or(0);
        let title_in_raw = sb_js::JsString::from_units(raw_units)
            .index_of(&title.as_str().into(), 0)
            .unwrap_or(0);
        return Ok(Some(HeadingLine {
            title,
            number,
            level: group(&markdown, 1).map_or(0, |h| len16(&h)),
            title_at: raw_at + title_in_raw,
        }));
    }
    let Some(plain) = numbered_heading_re().exec(line)? else {
        return Ok(None);
    };
    let title = trim(&group(&plain, 1).unwrap_or_default()).to_owned();
    let number = section_number_re().group(line)?;
    let level = number.as_ref().map_or(1, |n| n.split('.').count());
    let title_at = last_index_of16(line, &title, None).unwrap_or(0);
    Ok(Some(HeadingLine {
        title,
        number,
        level,
        title_at,
    }))
}

pub fn normalize_heading(h: &str) -> Result<String, JsError> {
    // THE NUMBERING FIRST, as a TOKEN.
    let unnumbered = re!(
        r"^\s*(?:\d{1,3}(?:\.\d{1,3})*\.?|[ivxlc]{1,6}\.(?=\s))[\s).-]*",
        "i"
    )
    .replace(h, "")?;
    let lower = to_lower_case(&unnumbered);
    let words = re!(r"[^\p{L}\p{N}\s]", "gu").replace(&lower, " ")?;
    let spaced = re!(r"\s+", "g").replace(&words, " ")?;
    Ok(trim(&spaced).to_owned())
}

struct Heading {
    title: String,
    level: usize,
    index: usize,
    line: String,
}

/// THE DOCUMENT'S OWN TITLE IS NOT A SECTION TO PLAN.
fn is_document_title(found: &[Heading], at: usize) -> Result<bool, JsError> {
    if at != 0 {
        return Ok(false);
    }
    let Some(head) = found.first() else {
        return Ok(false);
    };
    // A heading that carries its own section marker is a section, never the title.
    if re!(r"^\s*(?:§|\d|[IVXLC]+[.)]\s)", "u").test(&head.line)? {
        return Ok(false);
    }
    Ok(found.iter().any(|h| h.level > head.level))
}

pub fn extract_headings(gdd_text: &str) -> Result<Vec<String>, JsError> {
    let lines = split_lines(gdd_text);
    let mut found: Vec<Heading> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (index, raw) in lines.iter().enumerate() {
        // The heading AS WRITTEN, number and all: that spelling is what a plan's coveredSections
        // are matched against.
        let title = match heading_re().exec(raw)? {
            Some(m) => group(&m, 2),
            None => numbered_heading_re().group(raw)?,
        };
        let Some(title) = title else {
            continue;
        };
        let title = trim(&title).to_owned();
        let level = parse_heading_line(raw)?.map_or(1, |h| h.level);
        if len16(&title) < 3 || len16(&title) > 90 {
            continue;
        }
        // AN APPARATUS NAME OVER A SECTION THAT ASKS FOR WORK IS WORK.
        if is_trivial_heading(&normalize_heading(&title)?)?
            && !section_asks_for_work(&lines, index)?
        {
            continue;
        }
        let key = normalize_heading(&title)?;
        if key.is_empty() || seen.contains(&key) {
            continue;
        }
        seen.insert(key);
        found.push(Heading {
            title,
            level,
            index,
            line: re!(r"^#+\s*", "").replace(trim(raw), "")?,
        });
        if found.len() >= 81 {
            break;
        }
    }
    let mut titles = Vec::new();
    for (at, h) in found.iter().enumerate() {
        if is_document_title(&found, at)? && !section_asks_for_work(&lines, h.index)? {
            continue;
        }
        titles.push(h.title.clone());
    }
    titles.truncate(80);
    Ok(titles)
}

/// `text.split(/\r?\n/)`.
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let breaks = lines.len() - 1;
    for line in lines.iter_mut().take(breaks) {
        *line = line.strip_suffix('\r').unwrap_or(line);
    }
    lines
}

pub fn measure_gdd_scope(gdd_text: &str) -> Result<GddScope, JsError> {
    let text = gdd_text;
    let headings = extract_headings(text)?;
    let elements = extract_scheduled_elements(text, None)?.len();
    let levels = extract_numeric_claims(text)?
        .claims
        .into_iter()
        .find(|c| c.kind == ClaimKind::LevelCount)
        .map(|c| c.value);
    let screen = re!(
        r"\b(?:main menu|title screen|home screen|level select|pause menu|settings screen|shop screen|results? screen|win screen|lose screen|game over screen|hud|inventory screen|map screen|leaderboard)\b",
        "gi"
    );
    let mut named: Vec<String> = Vec::new();
    for m in screen.all(text)? {
        let name = to_lower_case(&group(&m, 0).unwrap_or_default());
        if !named.contains(&name) {
            named.push(name);
        }
    }
    let screens = named.len();
    let asks = GddAsks {
        audio: re!(r"\b(?:music|soundtrack|sfx|sound effects?|audio)\b", "i").test(text)?,
        save: re!(
            r"\b(?:sav(?:e|ed|es|ing)\b[^.\n]{0,30}\b(?:game|progress|state|cloud|slot)|cloud\s+save|autosave|persist(?:ence|ent)|player ?prefs)\b",
            "i"
        )
        .test(text)?,
        onboarding: re!(r"\b(?:tutorial|onboarding|ftue|first[- ]time user)\b", "i").test(text)?,
        settings: re!(r"\b(?:settings|options menu|accessibility)\b", "i").test(text)?,
        performance: re!(
            r"\b\d{2,3}\s*fps\b|\b(?:load(?:s|ing)?|boot|start-?up)\b[^.\n]{0,40}\b(?:under|within|less than|<)\s*\d",
            "i"
        )
        .test(text)?,
        build: re!(
            r"\b(?:android|ios|apk|ipa|aab|steam|standalone|webgl|itch\.io|app store|play store|platform)\b",
            "i"
        )
        .test(text)?,
        ui: screens > 0
            || re!(r"\b(?:ui flow|screen flow|menu flow|user interface)\b", "i").test(text)?,
    };
    // Ladder size from what is counted: foundations + integration are always two; every four
    // scheduled elements, every twenty-five levels, and each non-code area the document asks for is
    // a sprint of its own.
    let mut estimate = 2.0 + (elements as f64 / 4.0).ceil();
    if let Some(levels) = levels {
        estimate += (levels / 25.0).ceil();
    }
    if asks.ui || screens >= 2 {
        estimate += 1.0;
    }
    if asks.audio {
        estimate += 1.0;
    }
    if asks.save || asks.onboarding || asks.settings {
        estimate += 1.0;
    }
    if elements == 0 && levels.is_none() {
        estimate += 1.0; // a design with no schedule still has mechanics
    }
    let clamp = |n: f64, lo: f64, hi: f64| lo.max(hi.min(n));
    let min_milestones = clamp(estimate - 1.0, 3.0, 20.0);
    let max_milestones = clamp(estimate + 3.0, min_milestones + 1.0, 24.0);
    Ok(GddScope {
        headings,
        elements,
        levels,
        screens,
        asks,
        min_milestones,
        max_milestones,
    })
}

/// Headings no milestone claims. Short claims (under 4 units) never match anything.
pub fn uncovered_sections(headings: &[String], covered: &[String]) -> Result<Vec<String>, JsError> {
    let mut out = Vec::new();
    for h in headings {
        if len16(&normalize_heading(h)?) >= 4 && !heading_claimed_by(h, covered)? {
            out.push(h.clone());
        }
    }
    Ok(out)
}

/// Does any claim cover this heading?
pub fn heading_claimed_by(heading: &str, claims: &[String]) -> Result<bool, JsError> {
    let key = normalize_heading(heading)?;
    if len16(&key) < 4 {
        return Ok(false);
    }
    let normalized = claims
        .iter()
        .map(|c| normalize_heading(c))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(normalized
        .iter()
        .any(|c| len16(c) >= 4 && (*c == key || c.contains(&key) || key.contains(c.as_str()))))
}

/// The screen the document says the game OPENS ON, when it names one.
pub fn entry_screen_in_document(gdd_text: Option<&str>) -> Result<Option<String>, JsError> {
    let text = gdd_text.unwrap_or("");
    let boots_to = re!(
        r"\b(?:boots?|booting|launch(?:es|ing)?|starts?|opens?|resumes?)\b[^.\n;]{0,30}?\b(?:to|into|at|on)\s+(?:the\s+)?(home|main\s+menu|menu|title(?:\s+screen)?|start\s+screen|lobby|hub|dashboard|map)\b",
        "i"
    );
    let entry = re!(
        r"\b(home|main\s+menu|title\s+screen|start\s+screen|lobby|hub)\b[^.\n]{0,24}?\b(?:is\s+the\s+(?:entry|first|landing)|screen\s+is\s+(?:the\s+)?(?:entry|first))",
        "i"
    );
    let named = match boots_to.group(text)? {
        Some(named) => Some(named),
        None => entry.group(text)?,
    };
    let Some(named) = named else {
        return Ok(None);
    };
    let spaced = re!(r"\s+", "g").replace(&named, " ")?;
    Ok(Some(trim(&spaced).to_owned()))
}
