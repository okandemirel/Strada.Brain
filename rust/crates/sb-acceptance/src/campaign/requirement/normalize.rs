//! Wording normalization of `campaign/requirement-identity.ts`: the stemmer, the content tokens
//! and what a measured line says about the game.

use sb_js::JsError;
use sb_js::unicode::{Form, normalize};

use super::codec::requirement_text;

/// Words whose plural the suffix rules cannot reach.
pub const IRREGULAR_STEMS: &[(&str, &str)] = &[
    ("mice", "mous"),
    ("children", "child"),
    ("feet", "foot"),
    ("teeth", "tooth"),
    ("geese", "goos"),
    ("men", "man"),
    ("women", "woman"),
    ("lives", "lif"),
    ("knives", "knif"),
    ("analysis", "analysis"),
    ("analyses", "analysis"),
    ("axis", "axis"),
    ("axes", "axis"),
    ("crisis", "crisis"),
    ("crises", "crisis"),
    ("thesis", "thesis"),
    ("theses", "thesis"),
    ("hypothesis", "hypothesis"),
    ("hypotheses", "hypothesis"),
    ("diagnosis", "diagnosis"),
    ("diagnoses", "diagnosis"),
    ("parenthesis", "parenthesis"),
    ("parentheses", "parenthesis"),
    ("synopsis", "synopsis"),
    ("synopses", "synopsis"),
    ("matrix", "matrix"),
    ("matrices", "matrix"),
    ("vertex", "vertex"),
    ("vertices", "vertex"),
    ("index", "index"),
    ("indices", "index"),
    ("indexes", "index"),
    ("appendix", "appendix"),
    ("appendices", "appendix"),
];

/// What the original's lookup in a plain object answers for a name that object inherits: a
/// function (or the prototype itself), here as the text it turns into.
fn inherited_member(word: &str) -> Option<String> {
    let function = match word {
        "constructor" => "Object",
        "__proto__" => return Some("[object Object]".to_string()),
        "__defineGetter__"
        | "__defineSetter__"
        | "__lookupGetter__"
        | "__lookupSetter__"
        | "hasOwnProperty"
        | "isPrototypeOf"
        | "propertyIsEnumerable"
        | "toString"
        | "valueOf"
        | "toLocaleString" => word,
        _ => return None,
    };
    Some(format!("function {function}() {{ [native code] }}"))
}

/// A word's stem, lightly: enough that "restarts" meets "restart", "saving" meets "save" and
/// "levels" meets "level".
#[must_use]
pub fn stem_word(word: &str) -> String {
    if let Some((_, stem)) = IRREGULAR_STEMS.iter().find(|(from, _)| *from == word) {
        return (*stem).to_string();
    }
    if let Some(member) = inherited_member(word) {
        return member;
    }
    let mut w = match word.strip_suffix("ies") {
        Some(head) => format!("{head}y"),
        None => word.to_string(),
    };
    if let Some(head) = w.strip_suffix("sses") {
        return format!("{head}ss");
    }
    if w.ends_with("ss") {
        return w;
    }
    if let Some(head) = w.strip_suffix("ing").or_else(|| w.strip_suffix("ed")) {
        w = head.to_string();
    }
    if ["ches", "shes", "xes", "zes", "ses"]
        .iter()
        .any(|end| w.ends_with(end))
    {
        w.pop();
        w.pop();
    } else if w.ends_with("es")
        // `/[^s]s$/u` never matches behind an astral character: V8 starts an end-anchored
        // pattern two units before the end, inside the pair.
        || w.strip_suffix('s')
            .and_then(|head| head.chars().next_back())
            .is_some_and(|c| c != 's' && c <= '\u{ffff}')
    {
        w.pop();
    }
    if w.ends_with('e') {
        w.pop();
    }
    w
}

/// `text.normalize("NFKC")` as Node 26.15 has it: a code point its Unicode (17.0) does not assign
/// stays as it is and composes with nothing, while the normalizer's own tables are newer.
fn nfkc(text: &[u16]) -> Result<String, JsError> {
    let part = |start: usize, end: usize| {
        String::from_utf16_lossy(text.get(start..end).unwrap_or_default())
    };
    let mut out = String::new();
    let mut from = 0;
    for unassigned in &re!(r"\p{Cn}+", "gu").all_u(text)? {
        out.push_str(&normalize(&part(from, unassigned.index), Form::Nfkc));
        out.push_str(&part(unassigned.index, unassigned.end));
        from = unassigned.end;
    }
    out.push_str(&normalize(&part(from, text.len()), Form::Nfkc));
    Ok(out)
}

/// The wording, stripped of everything that is not the ask: the identity tail, markdown
/// decoration, a numbered-list prefix, the audit's verdict suffix, a run-specific tail, curly
/// punctuation, repeated whitespace, and case. Half a surrogate pair may come in as U+FFFD: no
/// pattern here tells the two apart, and they hash alike.
pub fn normalize_wording(text: &str) -> Result<String, JsError> {
    let leading = re!(r"^(?:[\s>*_`•·]|[-–—](?!\d))*(?:\d+[.)]\s+)*[\s>*_`]*", "u");
    let trailing = re!(r"[\s>*_`•·.]+$", "u");
    // "attempt 2", "(round 3 of 5)", "try #1".
    let run_tail = re!(
        r"[\s,;:—–-]*\(?\b(?:attempt|try|retry|round|pass|iteration)\b\s*#?\d+(?:\s*(?:of|\/)\s*\d+)?\)?\s*$",
        "i"
    );
    // The closed set of verdict tails the audit appends.
    let verdict_suffix = re!(
        r":\s*(?:absent|missing|not implemented|nothing implemented it|no milestone implemented it)\s*\.?\s*$",
        "i"
    );

    let w = nfkc(requirement_text(text)?.units())?;
    let w = re!("[‘’‛′]", "gu").replace(&w, "'")?;
    let w = re!("[“”″]", "gu").replace(&w, "\"")?;
    let w = re!("[‐-―−]", "gu").replace(&w, "-")?;
    let w = leading.replace(&w, "")?;
    let w = trailing.replace(&w, "")?;
    // The run tail first, or a verdict suffix hidden behind it is not at the end.
    let w = run_tail.replace(&w, "")?;
    let w = verdict_suffix.replace(&w, "")?;
    let w = trailing.replace(&w, "")?;
    // camelCase is split before case folding.
    let w = re!(r"(\p{Ll})(\p{Lu})", "gu").replace(&w, "$1 $2")?;
    let w = re!(r"\s+", "gu").replace(&w, " ")?;
    Ok(sb_js::to_lower_case(sb_js::trim(&w)))
}

/// Words dropped before the content fingerprint: articles, the copula and the modals.
const COSMETIC_FILLERS: &[&str] = &[
    "a", "an", "the", "is", "are", "be", "been", "being", "was", "were", "must", "should", "shall",
    "will", "would", "can", "may", "might", "that", "which", "does", "do", "did",
];

/// Negations, kept whatever their length.
const NEGATIONS: &[&str] = &[
    "not", "no", "never", "none", "nor", "without", "non", "cannot", "cant", "dont", "doesnt",
    "isnt",
];

/// "4,500" and "4.500" are 4500; "2.5" is 2.5. The sign and the approximation marker are part
/// of the value; a leading plus is not.
fn normalize_number(token: &str) -> Result<String, JsError> {
    let marker = match token.chars().next() {
        Some('-') => "-",
        Some('~' | '≈') => "~",
        _ => "",
    };
    let digits = token.trim_start_matches(['+', '-', '~', '≈']);
    let digits = if re!(r"^\d{1,3}(?:[.,]\d{3})+$", "u").test(digits)? {
        digits.replace(['.', ','], "")
    } else {
        digits.replace(',', "")
    };
    Ok(format!("{marker}{digits}"))
}

/// The content tokens of a wording, in order: numbers verbatim, operators canonicalized,
/// negations verbatim, every other word as its stem, fillers dropped.
pub fn content_tokens(text: &str) -> Result<Vec<String>, JsError> {
    // The order of the alternation matters: two-character comparisons, a marked number, a bare
    // number, the single symbols, then letters.
    let token = re!(
        r"<=|>=|==|!=|(?<![\p{L}\p{N}])[+\-~≈]\d+(?:[.,]\d+)*|\d+(?:[.,]\d+)*|[≤≥≠<>=+×÷%°$€£¥]|\p{L}+",
        "gu"
    );
    let number = re!(r"^[+\-~≈]?\d", "u");
    let operator = re!(r"^(?:<=|>=|==|!=|[≤≥≠<>=+×÷%°$€£¥])$", "u");

    let wording = normalize_wording(text)?;
    let mut out = Vec::new();
    for m in token.all(&wording)? {
        let Some(word) = crate::re::group(&m, 0) else {
            continue;
        };
        if number.test(&word)? {
            out.push(normalize_number(&word)?);
            continue;
        }
        if operator.test(&word)? {
            let canonical = match word.as_str() {
                "≤" => "<=",
                "≥" => ">=",
                "≠" => "!=",
                "==" => "=",
                "÷" => "/",
                other => other,
            };
            out.push(canonical.to_string());
            continue;
        }
        if NEGATIONS.contains(&word.as_str()) {
            out.push(word);
            continue;
        }
        if COSMETIC_FILLERS.contains(&word.as_str()) {
            continue;
        }
        // A stem that the suffix rules reduce to nothing keeps its word.
        let stem = stem_word(&word);
        out.push(if stem.is_empty() { word } else { stem });
    }
    Ok(out)
}

/// What a measured line says about the game: without its record label, the commit frame, and
/// Unity's container-folder and file-type words.
pub fn measured_content(fact: &str) -> Result<String, JsError> {
    // A Unity path. No folder runs across the start of the next path on the line.
    let unity_path = re!(
        r#"\b(?:Assets|Packages|ProjectSettings)\/(?:(?:(?!\b(?:Assets|Packages|ProjectSettings)\/)[^/,;:"`\n])+\/)*[\w.@-]*"#,
        "g"
    );
    // The folders in one that say what kind of file it holds, not which feature.
    let container_folder = re!(
        r"(?<! )\b(?:Assets|Packages|ProjectSettings|Scripts|Scenes|Prefabs|Resources|Plugins|Editor|Runtime|Art|Audio|Generated|Meshes|Models|Sprites|Textures|Materials|Animations|Shaders|Fonts|Settings)\/",
        "g"
    );

    let w = re!(r"^\s*(?:landed|shipped tree|document numbers):", "i").replace(fact, " ")?;
    let w = re!(r"\bcommitted\s+\d+\s+file\(s\)\s+as\s+`?[0-9a-f]+`?", "i").replace(&w, " ")?;
    let w = re!(r"\bfile\(s\)|\band\s+\d+\s+more\b", "gi").replace(&w, " ")?;
    let mut failed = None;
    let w = unity_path.0.with_borrow_mut(|r| {
        r.set_last_index(0);
        r.replace_with(&w, |m| {
            let path = crate::re::group(m, 0).unwrap_or_default();
            container_folder.replace(&path, " ").unwrap_or_else(|e| {
                failed = Some(e);
                path
            })
        })
    })?;
    if let Some(e) = failed {
        return Err(e);
    }
    re!(
        r"\.(?:cs|unity|asset|prefab|meta|asmdef|mat|shader|anim|controller|png|jpe?g|wav|mp3|ogg|obj|fbx|json|md)\b",
        "gi"
    )
    .replace(&w, " ")
}
