//! `campaign/how-to-run.ts`: `HOW_TO_RUN.md`, the file the person who opens the delivery reads
//! first. Every field is measured or declared unknown.

use sb_js::number::number_to_string;
use sb_js::path::{basename, join};
use sb_js::{JsError, JsString, len16, to_lower_case, trim, trim_end};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HowToRunFacts {
    /// Absolute project root: printed in the command line, not measured from.
    pub project_root: String,
    pub unity_version: Option<String>,
    /// Why the version is unknown.
    pub unity_version_note: Option<String>,
    pub entry_scene: Option<String>,
    pub entry_objects: Option<f64>,
    /// Why no entry scene could be named.
    pub entry_note: Option<String>,
    /// Enabled scenes matching scaffolding shape: the removable ones.
    pub scaffolding: Vec<String>,
    /// Enabled scenes matching neither rule: listed, never called removable.
    pub unclassified: Vec<String>,
    /// Enabled scenes that are not the entry scene.
    pub other_enabled: f64,
    /// The design document's core-mechanic sentence, verbatim.
    pub core_loop: Option<String>,
    pub core_loop_note: Option<String>,
    /// Project-relative path of the design document.
    pub gdd_path: Option<String>,
    /// The final milestone's observed test verdict, verbatim.
    pub suite_verdict: Option<String>,
    /// Whether that verdict came from the whole suite rather than a filter.
    pub suite_unfiltered: Option<bool>,
    pub suite_note: Option<String>,
    /// "PlayMode"/"EditMode" when the verdict names one.
    pub test_platform: Option<String>,
}

/// `{ version?, note? }`: exactly one of the two is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnityVersion {
    pub version: Option<String>,
    pub note: Option<String>,
}

fn unknown(note: Option<&str>) -> String {
    format!(
        "Unknown — {}",
        note.unwrap_or("nothing measured it and no reason was recorded")
    )
}

/// Node opens a folder and fails at the read, with `EISDIR`; Windows' own open refuses it. The
/// message Node has for that, where `path` is such a folder.
pub(crate) fn folder_read_refusal(path: &str) -> Option<String> {
    (cfg!(windows) && std::path::Path::new(path).is_dir()).then(|| {
        let said = sb_log::node_fs::node_error("EISDIR");
        format!("{}, read", sb_log::node_fs::reason(&said))
    })
}

/// `readFileSync(path, "utf8")`, failing with Node's message.
pub fn read_file_utf8(path: &str) -> Result<String, String> {
    use std::io::Read;

    if path.contains('\0') {
        return Err(sb_log::node_fs::null_byte_path("path", path));
    }
    let failed = |e: std::io::Error, rest: &str| format!("{}, {rest}", sb_log::node_fs::reason(&e));
    let mut file = std::fs::File::open(path).map_err(|e| {
        folder_read_refusal(path).unwrap_or_else(|| failed(e, &format!("open '{path}'")))
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| failed(e, "read"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The editor version off `ProjectVersion.txt`; `read` is [`read_file_utf8`] in the product.
pub fn read_unity_version(
    project_root: &str,
    read: impl FnOnce(&str) -> Result<String, String>,
) -> UnityVersion {
    // The name the person reads, in Unity's own form.
    let path = "ProjectSettings/ProjectVersion.txt";
    let note = |note: String| UnityVersion {
        version: None,
        note: Some(note),
    };
    let unreadable = |message: String| note(format!("{path} could not be read ({message})"));
    let raw = match read(&join(&[project_root, path])) {
        Ok(raw) => raw,
        Err(message) => return unreadable(message),
    };
    match re!(r"^m_EditorVersion:\s*(\S+)\s*$", "mu").group(&raw) {
        Ok(Some(version)) if !version.is_empty() => UnityVersion {
            version: Some(version),
            note: None,
        },
        Ok(_) => note(format!("{path} names no m_EditorVersion line")),
        Err(e) => unreadable(e.message),
    }
}

const CORE_LOOP_LABELS: [&str; 6] = [
    "core mechanic",
    "core mechanics",
    "core loop",
    "core gameplay",
    "core game loop",
    "core gameplay loop",
];

/// Whether the line, stripped of the decoration a converted document wraps a label in, is one
/// of the labels.
fn is_label(line: &str) -> Result<bool, JsError> {
    let head = re!(r"^[\s|>*_#-]+", "u").replace(line, "")?;
    let tail = re!(r"[\s|*_:]+$", "u").replace(&head, "")?;
    Ok(CORE_LOOP_LABELS.contains(&to_lower_case(trim(&tail)).as_str()))
}

/// How much of a very long value is quoted; the cut is always announced.
const CORE_LOOP_CHARS: usize = 600;

/// The design document's own statement of the core verb, where it names the field.
pub fn extract_core_loop(gdd_text: &str) -> Result<Option<JsString>, JsError> {
    let lines: Vec<&str> = gdd_text.split('\n').collect();
    for (i, &line) in lines.iter().enumerate() {
        if let Some((before, after)) = line
            .split_once(':')
            .filter(|(before, _)| !before.is_empty())
        {
            // `**Core loop:** value` puts the closing emphasis on the value side of the colon.
            let stripped = re!(r"^[\s*_]+", "u").replace(after, "")?;
            let inline_value = trim(&stripped);
            if !inline_value.is_empty() && is_label(before)? {
                return Ok(Some(truncate(inline_value)));
            }
        }
        if !is_label(line)? {
            continue;
        }
        // A bare label: the value is the next non-empty line, unless that is a heading or
        // another label.
        let Some(&next) = lines.iter().skip(i + 1).find(|l| !trim(l).is_empty()) else {
            continue;
        };
        if re!(r"^\s*#", "u").test(next)? || is_label(next)? {
            continue;
        }
        return Ok(Some(truncate(trim(next))));
    }
    Ok(None)
}

fn truncate(value: &str) -> JsString {
    let length = len16(value);
    if length <= CORE_LOOP_CHARS {
        return value.into();
    }
    let mut out = JsString::from(value).slice(0, Some(CORE_LOOP_CHARS as i64));
    out.push_str(&format!(
        "… (quoted to {CORE_LOOP_CHARS} of {length} chars)"
    ));
    out
}

/// Which suite the recorded verdict names; never assumed.
pub fn test_platform_from_verdict(verdict: Option<&str>) -> Result<Option<&'static str>, JsError> {
    let Some(verdict) = verdict else {
        return Ok(None);
    };
    if re!(r"\bPlayMode\b", "i").test(verdict)? {
        return Ok(Some("PlayMode"));
    }
    if re!(r"\bEditMode\b", "i").test(verdict)? {
        return Ok(Some("EditMode"));
    }
    Ok(None)
}

/// The command that re-runs the suite, owned in one place. The Unity executable is measured
/// nowhere, so it stays a placeholder.
pub fn suite_command(project_root: &str, test_platform: Option<&str>) -> String {
    format!(
        "<unity-editor> -runTests -batchmode -projectPath \"{project_root}\" -testPlatform {} \
         -testResults ./test-results.xml",
        test_platform.unwrap_or("<PlayMode|EditMode>")
    )
}

/// A string that is truthy in JavaScript.
fn given(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

pub fn render_how_to_run(facts: &HowToRunFacts) -> String {
    let mut lines: Vec<String> = vec![
        format!("# How to run {}", basename(&facts.project_root)),
        String::new(),
        "Written by Strada.Brain at delivery. Every line below is measured off this".to_owned(),
        "project; anything it could not measure says so instead of guessing.".to_owned(),
        String::new(),
        "## Open it".to_owned(),
        String::new(),
    ];
    let version = facts
        .unity_version
        .clone()
        .unwrap_or_else(|| unknown(facts.unity_version_note.as_deref()));
    let source = if given(&facts.unity_version).is_some() {
        "  _(ProjectSettings/ProjectVersion.txt)_"
    } else {
        ""
    };
    lines.push(format!("- **Unity version:** {version}{source}"));

    let entry_unknown = unknown(facts.entry_note.as_deref());
    if let Some(entry) = given(&facts.entry_scene) {
        let objects = facts.entry_objects.map_or_else(String::new, |n| {
            format!(", {} GameObjects", number_to_string(n))
        });
        lines.push(format!(
            "- **Entry scene:** `{entry}` — open it and press Play.  _(the richest scene enabled \
             in ProjectSettings/EditorBuildSettings.asset{objects})_"
        ));
    } else {
        lines.push(format!("- **Entry scene:** {entry_unknown}"));
    }

    lines.extend(["", "## Play it", ""].map(str::to_owned));
    let gdd_path = given(&facts.gdd_path);
    if let Some(core_loop) = given(&facts.core_loop) {
        let from = gdd_path.map_or_else(|| "the GDD".to_owned(), |p| format!("`{p}`"));
        lines.push(format!("> {core_loop}"));
        lines.push(String::new());
        lines.push(format!("_The game's core mechanic, quoted from {from}._"));
    } else {
        let read = gdd_path.map_or_else(String::new, |p| {
            format!(" Read the design document yourself: `{p}`.")
        });
        lines.push(format!(
            "{}.{read}",
            unknown(facts.core_loop_note.as_deref())
        ));
    }

    lines.extend(["", "## Prove the suite", ""].map(str::to_owned));
    if let Some(verdict) = given(&facts.suite_verdict) {
        let scope = if facts.suite_unfiltered == Some(true) {
            "  _(unfiltered — the whole suite was seen to pass)_"
        } else {
            "  _(FILTERED — this green covered a chosen subset, not the whole suite)_"
        };
        lines.push(format!("- **What delivery observed:** {verdict}{scope}"));
    } else {
        lines.push(format!(
            "- **What delivery observed:** {}",
            unknown(facts.suite_note.as_deref())
        ));
    }
    lines.extend(
        [
            "- **Re-run it** from the Unity Editor: Window ▸ General ▸ Test Runner ▸ Run All.",
            "- Or from a terminal, with your own Unity executable (its path is not measured here):",
            "",
            "```sh",
        ]
        .map(str::to_owned),
    );
    lines.push(suite_command(
        &facts.project_root,
        facts.test_platform.as_deref(),
    ));
    lines.push("```".to_owned());
    if given(&facts.test_platform).is_none() {
        lines.push(String::new());
        lines.push(
            "_Which suite to name is unknown: the recorded verdict does not name which suite ran._"
                .to_owned(),
        );
    }

    lines.extend(["", "## What is scaffolding", ""].map(str::to_owned));
    if given(&facts.entry_scene).is_none() {
        // No entry scene, nothing "besides" it.
        lines.push(format!(
            "{entry_unknown}. With no entry scene named, no other scene is judged as scaffolding."
        ));
    } else if facts.other_enabled == 0.0 {
        lines.push(
            "Build Settings enables the entry scene and nothing else — there is no scratch scene \
             to remove."
                .to_owned(),
        );
    } else {
        let plural = if facts.other_enabled == 1.0 { "" } else { "s" };
        lines.push(format!(
            "Build Settings enables {} scene{plural} besides the entry scene.",
            number_to_string(facts.other_enabled)
        ));
        lines.push(String::new());
        let listed = |scenes: &[String]| scenes.iter().map(|s| format!("- `{s}`")).collect();
        let scaffolding: Vec<String> = listed(&facts.scaffolding);
        if !scaffolding.is_empty() {
            lines.push(format!(
                "{} match the shape of verification scaffolding (a single-purpose name, or fewer \
                 than 3 GameObjects) and can be removed from Build Settings or deleted:",
                scaffolding.len()
            ));
            lines.push(String::new());
            lines.extend(scaffolding);
            lines.push(String::new());
        }
        let unclassified: Vec<String> = listed(&facts.unclassified);
        if !unclassified.is_empty() {
            lines.push(format!(
                "{} are **not classified as scaffolding** — nothing here can tell a small \
                 hand-authored scene from a scratch one, so decide for yourself:",
                unclassified.len()
            ));
            lines.push(String::new());
            lines.extend(unclassified);
            lines.push(String::new());
        }
        lines.push("Strada.Brain does not delete or disable scenes on its own.".to_owned());
    }

    format!("{}\n", trim_end(&lines.join("\n")))
}
