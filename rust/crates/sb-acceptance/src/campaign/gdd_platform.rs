//! `campaign/gdd-platform.ts`: the platform the design document asks for. The document's own
//! words decide the build target; when it names none, nothing is forced.

use sb_js::{JsError, JsString, last_index_of_units, to_lower_case, trim_units};

use crate::re::Pattern;

/// Targets unity_build_player accepts (Strada.MCP BUILD_TARGETS).
pub const BUILD_TARGETS: [BuildTarget; 6] = [
    BuildTarget::Android,
    BuildTarget::Ios,
    BuildTarget::Webgl,
    BuildTarget::Windows,
    BuildTarget::Macos,
    BuildTarget::Linux,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildTarget {
    Android,
    Ios,
    Webgl,
    Windows,
    Macos,
    Linux,
}

impl BuildTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            BuildTarget::Android => "android",
            BuildTarget::Ios => "ios",
            BuildTarget::Webgl => "webgl",
            BuildTarget::Windows => "windows",
            BuildTarget::Macos => "macos",
            BuildTarget::Linux => "linux",
        }
    }
}

/// Targets that are a handheld device: a desktop frame rate says nothing about them.
pub const MOBILE_TARGETS: [&str; 2] = ["android", "ios"];

/// The desktop operating systems: what a "PC" mention can already be saying.
const DESKTOP_TARGETS: [BuildTarget; 3] =
    [BuildTarget::Windows, BuildTarget::Macos, BuildTarget::Linux];

type Table = [(BuildTarget, Pattern); 6];

/// The OPERATING SYSTEM the document names. A storefront is not one.
const PLATFORM_SOURCES: [(BuildTarget, &str); 6] = [
    (BuildTarget::Android, r"\b(?:android)\b"),
    (BuildTarget::Ios, r"\b(?:ios|iphone|ipad|testflight)\b"),
    (
        BuildTarget::Webgl,
        r"\b(?:webgl|web ?browser|html5|play in the browser)\b",
    ),
    (BuildTarget::Windows, r"\b(?:windows|win64)\b"),
    (
        BuildTarget::Macos,
        r"\b(?:macos|mac os|osx|apple silicon|mac app|mac)\b",
    ),
    (BuildTarget::Linux, r"\b(?:linux|steamos|proton)\b"),
];

/// One pattern per platform, in table order.
macro_rules! per_platform {
    ($i:tt, $flags:expr) => {
        (PLATFORM_SOURCES[$i].0, re!(PLATFORM_SOURCES[$i].1, $flags))
    };
}

macro_rules! anchored {
    ($i:tt) => {
        re!(&anchor(PLATFORM_SOURCES[$i].1), "i")
    };
}

fn platform_patterns() -> Table {
    [
        per_platform!(0, "gi"),
        per_platform!(1, "gi"),
        per_platform!(2, "gi"),
        per_platform!(3, "gi"),
        per_platform!(4, "gi"),
        per_platform!(5, "gi"),
    ]
}

fn anchor(source: &str) -> String {
    format!("^(?:{source})")
}

fn anchored_patterns() -> [Pattern; 6] {
    [
        anchored!(0),
        anchored!(1),
        anchored!(2),
        anchored!(3),
        anchored!(4),
        anchored!(5),
    ]
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `text.slice(from, to)` for in-range non-negative ends.
fn cut(text: &[u16], from: usize, to: usize) -> &[u16] {
    let to = to.min(text.len());
    text.get(from.min(to)..to).unwrap_or_default()
}

fn from_index(text: &[u16], from: usize) -> &[u16] {
    cut(text, from, text.len())
}

fn index_of_newline(text: &[u16], from: usize) -> Option<usize> {
    from_index(text, from)
        .iter()
        .position(|&u| u == u16::from(b'\n'))
        .map(|p| p + from)
}

/// `text.lastIndexOf("\n", at) + 1`.
fn line_start(text: &[u16], at: usize) -> usize {
    last_index_of_units(text, &[u16::from(b'\n')], Some(at)).map_or(0, |p| p + 1)
}

/// Does this text OPEN with a platform's name?
pub fn opens_with_platform_name(text: &[u16]) -> Result<bool, JsError> {
    let trimmed = re!(r"^[\s,;:—–-]+", "u").replace_u(text, "")?;
    let head = cut(&trimmed, 0, 24);
    for pattern in anchored_patterns() {
        if pattern.test_u(head)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A list whose other name could be nothing but a platform.
const UNAMBIGUOUS: &str =
    r"(?:macos|osx|ios|linux|steamos|webgl|html5|iphone|ipad|pc|steam|google play|app store)";

/// A platform's name, for the patterns built around one.
fn any_platform() -> &'static str {
    r"(?:windows|android|mac(?:\s?os)?|osx|ios|linux|steamos|proton|webgl|html5|iphone|ipad|pc|steam|google play|play store|app store|itch\.io|web ?browser)"
}

/// "Windows and Mac", "PC / Android": one list of platforms.
fn listed_after() -> Pattern {
    re!(
        &format!(
            r"^\s*(?:,|/|&|\+|\band\b|\bor\b|\bthen\b|\bve\b)\s*{}\b",
            any_platform()
        ),
        "i"
    )
}

fn listed_before() -> Pattern {
    re!(
        &format!(
            r"\b{}\s*(?:,|/|&|\+|\band\b|\bor\b|\bthen\b|\bve\b)\s*$",
            any_platform()
        ),
        "i"
    )
}

/// Release wording, or a platform label, in front of the name.
fn release_before() -> Pattern {
    re!(
        r"(?:\b(?:platforms?|targets?(?:\s+(?:os|platforms?|devices?))?)\s*(?:[:=|–—-]|\bis\b|\bare\b)|\b(?:os|primary|secondary|device|hedef)\s*[:=|]|\b(?:release[sd]?|releasing|launch(?:es|ing)?|ship(?:s|ped|ping)?|publish(?:ed|ing)?|available|port(?:s|ed|ing)?|build(?:s|ing)?|run(?:s|ning)?|deploy(?:s|ed|ing)?|distribut(?:e|es|ed|ing))\s+(?:on|to|for)|\bsupport(?:s|ed|ing)?|\b(?:game|title|app|build|release|we)\s+targets?)\s*(?:the\s+)?$",
        "i"
    )
}

fn strip_one_trailing_dot(line: &[u16]) -> &[u16] {
    line.strip_suffix(&[u16::from(b'.')]).unwrap_or(line)
}

/// Does this mention of an ordinary word name a platform?
fn names_a_platform(text: &[u16], at: usize, length: usize) -> Result<bool, JsError> {
    let word = cut(text, at, at + length);
    // Names that are also ordinary words.
    if !re!(r"^(?:windows|android|mac|proton)$", "i").test_u(word)? {
        return Ok(true);
    }
    let before = cut(text, at.saturating_sub(60), at);
    let after = cut(text, at + length, at + length + 40);
    let hardware_after = re!(
        r"^(?:\s*(?:build|builds(?=\s+(?:are|is|will|must|should|ship))|phones?|smartphones?|tablets?|devices?|handsets?|executables?|standalone|apk|aab)\b|(?:['’]\p{L}+)?\s+(?:telefon|tablet|cihaz|sürüm)\p{L}*|['’][dt][ae]\s+(?:çalış|oyna|yayın|yayımla|sunul|açıl)\p{L}*|\s+(?:is|will\s+be)\s+(?:the|our|a)\s+(?:(?:only|main|primary|first|sole|launch)\s+)*(?:target|platform)\b)",
        "iu"
    );
    if release_before().test_u(before)? || hardware_after.test_u(after)? {
        return Ok(true);
    }
    // "A puzzle game (Android)."
    if re!(
        r"\b(?:game|title|app|release|version|build|port|edition)\s*\(\s*$",
        "i"
    )
    .test_u(before)?
        && re!(r"^\s*[),/]", "").test_u(after)?
    {
        return Ok(true);
    }
    let start = line_start(text, at);
    let line_end = index_of_newline(text, at);
    let line = cut(text, start, line_end.unwrap_or(text.len()));
    // A bulleted, numbered or table line holding nothing but platform names.
    let platform_item = re!(
        &format!(
            r"^\s*(?:[-*•|]|\d+[.)])\s*(?:{}[\s,/&+|]*(?:and\s+)?)+\s*$",
            any_platform()
        ),
        "i"
    );
    if platform_item.test_u(line)? {
        return Ok(true);
    }
    let named = re!(r"^\p{Lu}", "u").test_u(word)?;
    // "Android: portrait only", opening its line.
    let labelled_after = re!(
        r"^\s*:\s*(?:portrait|landscape|only|first|primary|phones?|tablets?|api\b|version|minimum|min\.|\d)",
        "i"
    );
    if named && trim_units(cut(text, start, at)).is_empty() && labelled_after.test_u(after)? {
        return Ok(true);
    }
    // The name alone on its line, in a document that never uses the word as an ordinary one.
    if named && strip_one_trailing_dot(trim_units(line)) == word {
        let lower = to_lower_case(&String::from_utf16_lossy(word));
        let ordinary = sb_js::Regex::new(&format!(r"(?<![\p{{L}}]){lower}"), "u")?
            .engine()
            .try_test(text)?;
        if !ordinary {
            return Ok(true);
        }
    }
    // "windows of opportunity" is no operating system.
    if re!(r"^\s+of\b", "i").test_u(after)? {
        return Ok(false);
    }
    // Under a "Platforms" heading, as far as the next heading.
    let above: Vec<&[u16]> = cut(text, start.saturating_sub(400), start)
        .split(|&u| u == u16::from(b'\n'))
        .filter(|l| !trim_units(l).is_empty())
        .collect();
    let heading = re!(
        r"^[\s#*|\d.)-]*(?:(?:target|supported|release)\s+)?(?:platforms?\b|hedef\s+platform|platformlar)",
        "iu"
    );
    for line in above.iter().rev().take(6) {
        if heading.test_u(line)? {
            return Ok(true);
        }
        if line.first() == Some(&u16::from(b'#')) {
            break;
        }
    }
    // In lower case too: "for android and ios", "android için bir oyun".
    let turkish_for_it = re!(
        &format!(
            r"^(?:['’]\p{{L}}+)?(?:\s*(?:,|/|\bve\b)\s*{})*\s+(?:için(?!de)|sürüm)",
            any_platform()
        ),
        "iu"
    );
    let made_for = re!(
        r"\b(?:game|title|app|release|version|build|port|edition|oyun|apk)\b[^.;!?\n]{0,30}\bfor\s+$",
        "i"
    );
    if turkish_for_it.test_u(after)?
        || (made_for.test_u(before)? && re!(r"^\s*(?:$|[.,;!?)\n])", "").test_u(after)?)
    {
        return Ok(true);
    }
    let unambiguous_after = re!(
        &format!(r"^\s*(?:,|/|&|\+|\band\b|\bor\b|\bve\b)\s*{UNAMBIGUOUS}\b"),
        "i"
    );
    let unambiguous_before = re!(
        &format!(r"\b{UNAMBIGUOUS}\s*(?:,|/|&|\+|\band\b|\bor\b|\bve\b)\s*$"),
        "i"
    );
    if unambiguous_after.test_u(after)? || unambiguous_before.test_u(before)? {
        return Ok(true);
    }
    if !named {
        return Ok(false);
    }
    // Weaker signs, read only beside the name written as a name.
    let name_after = re!(
        r"^(?:['’]\p{L}+)?\s*(?:\d{1,2}(?![\d\p{L}])|\+|(?:only|first|later|too)(?=\s*(?:$|[.,;:!?)|\n]))|(?:release|version|port|edition|app|game|title|pc|desktop|store|users|launch|support|platform|x64)\b|sürüm|oyun|için)",
        "iu"
    );
    let name_before = re!(r"\b(?:on|for)\s+$", "i");
    if name_after.test_u(after)? || name_before.test_u(before)? {
        return Ok(true);
    }
    // "An Android puzzle game."
    if re!(r"\b(?:an?|this|the)\s+$", "i").test_u(before)?
        && re!(r"^\s+\p{Ll}[\p{Ll}-]*\s+(?:game|title)\b", "u").test_u(after)?
    {
        return Ok(true);
    }
    if listed_after().test_u(after)? || listed_before().test_u(before)? {
        return Ok(true);
    }
    let mut sentence = re!(r"[;!?\n]|\.\s+(?=\p{Lu})", "u")
        .split_u(before)?
        .pop()
        .unwrap_or_default();
    sentence.extend_from_slice(word);
    sentence.extend(
        re!(r"[;!?\n]|\.(?:\s|$)", "u")
            .split_u(after)?
            .into_iter()
            .next()
            .unwrap_or_default(),
    );
    // A sentence about a frame rate or a start-up budget.
    if re!(
        r"\b(?:fps|frame\s?rate|frames\s+per\s+second|boots?|cold\s+start)\b",
        "i"
    )
    .test_u(&sentence)?
    {
        return Ok(true);
    }
    // A sentence about other platforms or hardware: no evidence for a word that opens it.
    Ok(!re!(r"(?:^|[.!?;\n])[\s#>*•|-]*$", "").test_u(before)?
        && re!(
            r"\b(?:mobile|desktop|consoles?|handheld|macos|ios|linux|webgl|steam)\b",
            "i"
        )
        .test_u(&sentence)?)
}

/// Words that deny the platform they precede: "no iOS release", "not on Steam". Within the
/// clause.
fn is_excluded(text: &[u16], at: usize) -> Result<bool, JsError> {
    let window = cut(text, at.saturating_sub(40), at);
    let boundary = window
        .iter()
        .rposition(|&u| [b';', b'.', b'\n'].iter().any(|&c| u == u16::from(c)));
    re!(
        r"\b(?:no|not|never|without|excluding|apart from|other than)\b[^.\n]{0,20}$",
        "i"
    )
    .test_u(boundary.map_or(window, |b| from_index(window, b + 1)))
}

/// The operating systems the document names only to refuse: "no iOS version".
pub fn refused_targets(gdd_text: Option<&str>) -> Result<Vec<BuildTarget>, JsError> {
    let text = without_emphasis(&units(gdd_text.unwrap_or("")))?;
    let mut out = Vec::new();
    for (target, re) in platform_patterns() {
        for m in re.all_u(&text)? {
            if is_excluded(&text, m.index)? {
                out.push(target);
                break;
            }
        }
    }
    Ok(out)
}

/// A "PC" that names a DISTRIBUTION, not a build target.
fn pc_names_distribution_only(text: &[u16], at: usize, length: usize) -> Result<bool, JsError> {
    let before = cut(text, at.saturating_sub(40), at);
    let after = cut(text, at + length, at + length + 28);
    let via_store = re!(
        r"\b(?:google play\s+games|play games|bluestacks|emulator|emulation|compatibility layer)\b[^.\n]{0,24}$",
        "i"
    );
    if via_store.test_u(before)?
        || re!(r"\bcompatib\w*\s+(?:with\s+)?$", "i").test_u(before)?
        || re!(r"^\s*[-–—]?\s*compatib\w*", "i").test_u(after)?
    {
        return Ok(true);
    }
    // "a test PC (with an emulator installed)".
    let layer_paren = re!(
        r"^[^.\n)]{0,24}?\([^)\n]{0,40}?\b(?:google play\s+games|play games|bluestacks|emulator|emulation|compatibility layer)\b",
        "i"
    );
    if layer_paren.test_u(cut(text, at + length, at + length + 72))? {
        return Ok(true);
    }
    let clause = clause_after(cut(text, at + length, at + length + 48))?;
    let layer = re!(
        r"\b(?:google play\s+games|play games|bluestacks|emulator|emulation|compatibility layer)\b",
        "gi"
    );
    if let Some(m) = layer.all_u(clause)?.first() {
        return Ok(!coordinator().test_u(cut(clause, 0, m.index))?);
    }
    Ok(false)
}

/// Words that separate two requests from one.
fn coordinator() -> Pattern {
    re!(
        r"\b(?:and|or|plus|also|then|later|as well as)\b|[,;&/]",
        "i"
    )
}

/// The clause around an index: never across a sentence end or a line break.
fn clause_after(text: &[u16]) -> Result<&[u16], JsError> {
    let end = re!(r"[.\n!?;]", "").exec_u(text)?;
    Ok(end.map_or(text, |m| cut(text, 0, m.index)))
}

fn clause_before(text: &[u16]) -> &[u16] {
    let cut_at = text.iter().rposition(|&u| {
        [b'.', b'\n', b'!', b'?', b';']
            .iter()
            .any(|&c| u == u16::from(c))
    });
    cut_at.map_or(text, |c| from_index(text, c + 1))
}

/// Is this mention QUALIFIED by an operating system in the same noun phrase?
fn qualified_by_os(text: &[u16], at: usize, length: usize, os: Pattern) -> Result<bool, JsError> {
    let after = clause_after(cut(text, at + length, at + length + 48))?;
    if let Some(m) = os.all_u(after)?.first()
        && !coordinator().test_u(cut(after, 0, m.index))?
    {
        return Ok(true);
    }
    let before = clause_before(cut(text, at.saturating_sub(48), at));
    if let Some(prior) = os.all_u(before)?.last()
        && !coordinator().test_u(from_index(before, prior.end))?
    {
        return Ok(true);
    }
    Ok(false)
}

fn os_word() -> Pattern {
    re!(&PLATFORM_SOURCES.map(|(_, s)| s).join("|"), "gi")
}

fn desktop_os() -> Pattern {
    re!(
        &PLATFORM_SOURCES
            .iter()
            .filter(|(t, _)| DESKTOP_TARGETS.contains(t))
            .map(|(_, s)| *s)
            .collect::<Vec<_>>()
            .join("|"),
        "gi"
    )
}

/// The platform a build's OWN words name: its target string or its artifact path.
pub fn target_of_build(text: Option<&str>) -> Result<Option<BuildTarget>, JsError> {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    // THE ARTIFACT'S OWN NAME: a directory above it names nothing about it.
    let name = text.rsplit(['/', '\\']).next().unwrap_or_default();
    let t = to_lower_case(name);
    let t = t.as_str();
    let ios_word = || re!(r"\bios\b|iphone|ipad", "").test(t);
    // A DEFINITIVE EXTENSION OUTRANKS A KEYWORD.
    Ok(if re!(r"\.(?:apk|aab)$", "").test(t)? {
        Some(BuildTarget::Android)
    } else if re!(r"\.ipa$", "").test(t)? {
        Some(BuildTarget::Ios)
    } else if re!(r"\.html?$", "").test(t)? {
        Some(BuildTarget::Webgl)
    } else if re!(r"\.exe$", "").test(t)? {
        Some(BuildTarget::Windows)
    } else if re!(r"\.app\/?$", "").test(t)? {
        Some(if ios_word()? {
            BuildTarget::Ios
        } else {
            BuildTarget::Macos
        })
    } else if re!(r"\.x86_64$", "").test(t)? {
        Some(BuildTarget::Linux)
    } else if t.contains("android") {
        Some(BuildTarget::Android)
    } else if ios_word()? {
        Some(BuildTarget::Ios)
    } else if t.contains("webgl") {
        Some(BuildTarget::Webgl)
    } else if re!(r"windows|win64|win32", "").test(t)? {
        Some(BuildTarget::Windows)
    } else if re!(r"osx|macos|mac os|darwin", "").test(t)? {
        Some(BuildTarget::Macos)
    } else if t.contains("linux") {
        Some(BuildTarget::Linux)
    } else {
        None
    })
}

/// Did this build produce the platform the document asked for?
pub fn build_satisfies_target(
    requested: Option<&str>,
    built_target: Option<&str>,
    artifact_path: Option<&str>,
) -> Result<bool, JsError> {
    let Some(requested) = requested.filter(|r| !r.is_empty()) else {
        return Ok(true);
    };
    let from_label = target_of_build(built_target)?;
    let from_artifact = target_of_build(artifact_path)?;
    // CONTRADICTORY EVIDENCE PROVES NOTHING.
    if let (Some(a), Some(b)) = (from_label, from_artifact)
        && a != b
    {
        return Ok(false);
    }
    let named = from_label.or(from_artifact);
    Ok(named.is_none_or(|n| n.as_str() == requested))
}

#[derive(Clone, Debug, PartialEq)]
pub struct GddPlatform {
    /// The build target to ask for: the FIRST platform the document names.
    pub target: Option<BuildTarget>,
    /// Every platform the document asks for, in the order it names them.
    pub targets: Vec<BuildTarget>,
    /// True when the document describes a handheld device, whatever the store.
    pub handheld: bool,
    /// The sentence the decision came from.
    pub evidence: Option<JsString>,
}

/// A handheld word with no store named: target unresolved.
const HANDHELD_SOURCE: &str = r"\b(?:mobile|phones?|handheld|tablets?|smartphones?)\b";

struct Hits<'a> {
    text: &'a [u16],
    hits: Vec<(BuildTarget, usize)>,
}

impl Hits<'_> {
    fn collect(
        &mut self,
        patterns: &[(BuildTarget, Pattern)],
        accept: impl Fn(&[u16], usize, usize, BuildTarget) -> Result<bool, JsError>,
    ) -> Result<(), JsError> {
        for &(target, re) in patterns {
            if self.hits.iter().any(|h| h.0 == target) {
                continue;
            }
            // EVERY occurrence, not the first.
            for m in re.all_u(self.text)? {
                // A platform the document EXCLUDES is not a platform it asks for.
                if is_excluded(self.text, m.index)? {
                    continue;
                }
                if !accept(self.text, m.index, m.end - m.index, target)? {
                    continue;
                }
                self.hits.push((target, m.index));
                break;
            }
        }
        Ok(())
    }
}

pub fn gdd_platform(gdd_text: Option<&str>) -> Result<GddPlatform, JsError> {
    platform_of(&units(gdd_text.unwrap_or("")))
}

/// [`gdd_platform`] of a text that may hold half a surrogate pair.
pub(crate) fn platform_of(gdd_text: &[u16]) -> Result<GddPlatform, JsError> {
    if gdd_text.is_empty() {
        return Ok(GddPlatform {
            target: None,
            targets: Vec::new(),
            handheld: false,
            evidence: None,
        });
    }
    let text = without_emphasis(gdd_text)?;
    let mut found = Hits {
        text: &text,
        hits: Vec::new(),
    };
    // A DESKTOP OS NAMED AS A COMPATIBILITY LAYER is not a build target either.
    found.collect(&platform_patterns(), |text, at, length, target| {
        Ok(names_a_platform(text, at, length)?
            && (!DESKTOP_TARGETS.contains(&target)
                || !pc_names_distribution_only(text, at, length)?))
    })?;
    // …and a storefront names a platform the OS patterns did NOT. One QUALIFIED BY AN OS, on
    // either side, names no platform of its own.
    let storefronts = [
        (
            BuildTarget::Android,
            re!(r"\b(?:google play|play store)\b", "gi"),
        ),
        (BuildTarget::Ios, re!(r"\b(?:app store)\b", "gi")),
        (BuildTarget::Webgl, re!(r"\bitch\.io\b", "gi")),
        (BuildTarget::Windows, re!(r"\bsteam\b", "gi")),
    ];
    found.collect(&storefronts, |text, at, length, _| {
        Ok(!qualified_by_os(text, at, length, os_word())?)
    })?;
    // "PC" names a desktop without saying which; it is resolved where it stands.
    let generic_desktop = [(
        BuildTarget::Windows,
        re!(r"\bpc(?:\s+(?:build|release|version))?\b", "gi"),
    )];
    found.collect(&generic_desktop, |text, at, length, _| {
        Ok(!qualified_by_os(text, at, length, desktop_os())?
            && !pc_names_distribution_only(text, at, length)?)
    })?;
    let mut hits = found.hits;
    let handheld_match = re!(HANDHELD_SOURCE, "i").exec_u(&text)?;
    let handheld =
        handheld_match.is_some() || hits.iter().any(|h| MOBILE_TARGETS.contains(&h.0.as_str()));
    if hits.is_empty() {
        return Ok(GddPlatform {
            target: None,
            targets: Vec::new(),
            handheld,
            evidence: handheld_match.map(|m| sentence_at(&text, m.index)),
        });
    }
    // THE FIRST NAMED PLATFORM IS THE TARGET, and every named platform is carried.
    hits.sort_by_key(|h| h.1);
    let first = hits.first().copied();
    Ok(GddPlatform {
        target: first.map(|h| h.0),
        targets: hits.iter().map(|h| h.0).collect(),
        handheld,
        evidence: first.map(|h| sentence_at(&text, h.1)),
    })
}

/// Does the document ask for a phone or tablet build?
pub fn asks_for_mobile(gdd_text: Option<&str>) -> Result<bool, JsError> {
    let platform = gdd_platform(gdd_text)?;
    if platform
        .targets
        .iter()
        .any(|t| MOBILE_TARGETS.contains(&t.as_str()))
    {
        return Ok(true);
    }
    let Some(gdd_text) = gdd_text.filter(|t| !t.is_empty() && platform.handheld) else {
        return Ok(false);
    };
    let text = without_emphasis(&units(gdd_text))?;
    for m in re!(HANDHELD_SOURCE, "gi").all_u(&text)? {
        let at = m.index;
        if is_excluded(&text, at)? {
            continue;
        }
        if platform.targets.is_empty() {
            return Ok(true);
        }
        let before = cut(&text, at.saturating_sub(60), at);
        let after = cut(&text, m.end, m.end + 40);
        // Release wording before it, or a platform listed beside it.
        if release_before().test_u(before)?
            || listed_before().test_u(before)?
            || listed_after().test_u(after)?
            || re!(r"^\s+(?:version|release|build|port|edition)\b", "i").test_u(after)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// "**Platform:** Android" says what "Platform: Android" says.
fn without_emphasis(gdd_text: &[u16]) -> Result<Vec<u16>, JsError> {
    re!(r"\*\*|__|`|(?<=\S)\*|\*(?=\S)", "g").replace_u(gdd_text, "")
}

fn sentence_at(text: &[u16], index: usize) -> JsString {
    let from = line_start(text, index);
    let to = index_of_newline(text, index).unwrap_or_else(|| text.len().min(from + 200));
    let trimmed = trim_units(cut(text, from, to));
    JsString::from_units(cut(trimmed, 0, 200).to_vec())
}

/// Does a frame rate measured in `built_target` answer a claim made for this platform?
pub fn frame_rate_answers_platform(
    platform: &GddPlatform,
    built_target: Option<&str>,
) -> Result<bool, JsError> {
    let Some(built_target) = built_target.filter(|t| !t.is_empty()) else {
        return Ok(!platform.handheld);
    };
    // THE CANONICAL TARGET, through the same parser the build acceptance uses.
    let canonical = target_of_build(Some(built_target))?;
    let built = to_lower_case(match canonical {
        Some(target) => target.as_str(),
        None => built_target,
    });
    // ANY target the document named answers, not only the first.
    let named: Vec<BuildTarget> = if platform.targets.is_empty() {
        platform.target.into_iter().collect()
    } else {
        platform.targets.clone()
    };
    if !named.is_empty() {
        return Ok(named.iter().any(|t| built.contains(t.as_str())));
    }
    if !platform.handheld {
        return Ok(true);
    }
    Ok(MOBILE_TARGETS.iter().any(|t| built.contains(t)))
}

/// The platform of a machine, by Node's `process.platform` name.
pub fn host_target_of(platform: &str) -> Option<BuildTarget> {
    match platform {
        "darwin" => Some(BuildTarget::Macos),
        "win32" => Some(BuildTarget::Windows),
        "linux" => Some(BuildTarget::Linux),
        _ => None,
    }
}

/// `hostTarget()`: the platform of the machine this process is running on.
pub fn host_target() -> Option<BuildTarget> {
    host_target_of(match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    })
}

/// Is this artifact built for a DIFFERENT machine than the one holding it?
pub fn artifact_is_foreign(
    artifact_path: Option<&str>,
    host: Option<BuildTarget>,
) -> Result<bool, JsError> {
    let built = target_of_build(artifact_path)?;
    Ok(matches!((built, host), (Some(b), Some(h)) if b != h))
}
