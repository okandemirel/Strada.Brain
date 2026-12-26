//! `campaign/scene-hygiene.ts`: which scene is the game, and what else the delivery left in the
//! build. Nothing here deletes or disables anything.

use std::collections::{HashMap, HashSet};

use sb_js::path::{basename, join};
use sb_js::{JsError, to_lower_case};

use super::how_to_run::read_file_utf8;

/// One scene listed in Build Settings, with what its file holds.
#[derive(Clone, Debug, PartialEq)]
pub struct HygieneScene {
    /// Project-relative path exactly as Build Settings records it.
    pub path: String,
    /// `GameObject` count; `None` when the scene file could not be read.
    pub objects: Option<f64>,
}

/// A scene that was read.
#[derive(Clone, Debug, PartialEq)]
pub struct CountedScene {
    pub path: String,
    pub objects: f64,
}

/// The two states in which delivery may not be declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneHygieneRefusalKind {
    NoEnabledScene,
    EntryUnidentifiable,
}

impl SceneHygieneRefusalKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SceneHygieneRefusalKind::NoEnabledScene => "no-enabled-scene",
            SceneHygieneRefusalKind::EntryUnidentifiable => "entry-unidentifiable",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneHygieneRefusal {
    pub kind: SceneHygieneRefusalKind,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneHygieneReport {
    /// False when Build Settings could not be read at all; see `note`.
    pub measurable: bool,
    pub note: Option<String>,
    /// Every scene enabled in Build Settings, in the order the file lists them.
    pub enabled: Vec<HygieneScene>,
    /// The first enabled scene, which is what the player loads.
    pub entry: Option<CountedScene>,
    /// The richest non-scaffolding enabled scene, when it is not the entry.
    pub richest: Option<CountedScene>,
    /// The scene the build opens when it is not the one recommended.
    pub build_opens_instead: Option<CountedScene>,
    /// Enabled scenes tying the entry scene's object count.
    pub entry_tied: Vec<String>,
    pub other_enabled: usize,
    pub scaffolding: Vec<HygieneScene>,
    pub unclassified: Vec<HygieneScene>,
    /// Enabled scenes whose file could not be read (counted as neither).
    pub unreadable: Vec<String>,
    pub refusal: Option<SceneHygieneRefusal>,
}

/// The original's `SceneHygieneIo`; the error is the thrown `Error`'s message.
pub trait SceneHygieneIo {
    fn read_file(&self, path: &str) -> Result<String, String>;
    fn exists(&self, path: &str) -> bool;
}

/// `readFileSync` and `existsSync`.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultSceneHygieneIo;

impl SceneHygieneIo for DefaultSceneHygieneIo {
    fn read_file(&self, path: &str) -> Result<String, String> {
        read_file_utf8(path)
    }

    fn exists(&self, path: &str) -> bool {
        std::path::Path::new(path).exists()
    }
}

/// Scene names that say "this exists to check something", matched as whole word tokens.
const SCAFFOLDING_TOKENS: [&[&str]; 6] = [
    &["test", "scene"],
    &["smoke", "test"],
    &["sandbox"],
    &["scratch"],
    &["playground"],
    &["debug"],
];

/// The file name as lower-case word tokens.
fn scene_name_tokens(file_name: &str) -> Result<Vec<String>, JsError> {
    let base = re!(r"\.unity$", "iu").replace(file_name, "")?;
    let words = re!(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+|[0-9]+", "gu").all(&base)?;
    Ok(words
        .iter()
        .filter_map(|m| crate::re::group(m, 0))
        .map(|t| to_lower_case(&t))
        .collect())
}

fn is_scaffolding_name(file_name: &str) -> Result<bool, JsError> {
    let tokens = scene_name_tokens(file_name)?;
    Ok(SCAFFOLDING_TOKENS.iter().any(|sequence| {
        tokens
            .windows(sequence.len())
            .any(|window| window.iter().zip(sequence.iter()).all(|(t, w)| t == w))
    }))
}

/// Below this, a scene cannot hold a game.
const MIN_GAME_OBJECTS: f64 = 3.0;

/// Scenes enabled in Build Settings. `path:` is read to end of line: Unity does not quote it.
fn enabled_scene_paths(raw: &str) -> Result<Vec<String>, JsError> {
    let matches = re!(r"enabled:\s*1\s*\r?\n\s*path:\s*(.+?)\s*\r?$", "gmu").all(raw)?;
    Ok(matches
        .iter()
        .filter_map(|m| crate::re::group(m, 1))
        .filter(|p| !p.is_empty())
        .collect())
}

/// `GameObject` and `PrefabInstance` blocks: a prefab instance is content.
fn count_objects(text: &str) -> Result<f64, JsError> {
    let objects = re!(r"^GameObject:", "gmu").all(text)?.len();
    let prefabs = re!(r"^PrefabInstance:", "gmu").all(text)?.len();
    #[allow(clippy::cast_precision_loss)] // blocks of one file
    Ok((objects + prefabs) as f64)
}

pub fn assess_scene_hygiene(
    project_root: &str,
    io: &dyn SceneHygieneIo,
) -> Result<SceneHygieneReport, JsError> {
    let settings_path = join(&[project_root, "ProjectSettings", "EditorBuildSettings.asset"]);
    let read = if io.exists(&settings_path) {
        io.read_file(&settings_path)
    } else {
        Err("not found".to_owned())
    };
    let raw = match read {
        Ok(raw) => raw,
        Err(message) => {
            // Unmeasurable is not a refusal.
            return Ok(SceneHygieneReport {
                measurable: false,
                note: Some(format!(
                    "ProjectSettings/EditorBuildSettings.asset could not be read ({message}) — \
                     which scene to open was NOT measured"
                )),
                ..SceneHygieneReport::default()
            });
        }
    };

    let paths = enabled_scene_paths(&raw)?;
    if paths.is_empty() {
        return Ok(SceneHygieneReport {
            measurable: true,
            refusal: Some(SceneHygieneRefusal {
                kind: SceneHygieneRefusalKind::NoEnabledScene,
                detail: "Build Settings lists no scene is enabled — a build with no enabled scene opens on nothing"
                    .to_owned(),
            }),
            ..SceneHygieneReport::default()
        });
    }

    let mut unreadable = Vec::new();
    let enabled: Vec<HygieneScene> = paths
        .into_iter()
        .map(|path| {
            // A count that throws is caught with the read.
            let objects = io
                .read_file(&join(&[project_root, &path]))
                .ok()
                .and_then(|text| count_objects(&text).ok());
            if objects.is_none() {
                unreadable.push(path.clone());
            }
            HygieneScene { path, objects }
        })
        .collect();

    let readable: Vec<CountedScene> = enabled
        .iter()
        .filter_map(|s| {
            Some(CountedScene {
                path: s.path.clone(),
                objects: s.objects?,
            })
        })
        .collect();
    // A path listed twice keeps its last place, as the original's `Map` does.
    let build_index: HashMap<&str, usize> = enabled
        .iter()
        .enumerate()
        .map(|(i, s)| (s.path.as_str(), i))
        .collect();
    let place = |s: &CountedScene| build_index.get(s.path.as_str()).copied().unwrap_or(0);
    let mut non_scaffolding = Vec::new();
    for scene in &readable {
        if !is_scaffolding_name(basename(&scene.path))? {
            non_scaffolding.push(scene);
        }
    }
    let mut pool = if non_scaffolding.is_empty() {
        readable.iter().collect()
    } else {
        non_scaffolding
    };
    // The richest first; a tie breaks on build order.
    pool.sort_by(|a, b| {
        b.objects
            .total_cmp(&a.objects)
            .then_with(|| place(a).cmp(&place(b)))
    });
    let richest = pool.first().copied();
    // The build opens the first enabled scene it can load.
    let first_readable = enabled
        .iter()
        .find(|sc| readable.iter().any(|r| r.path == sc.path));
    let first_usable = readable
        .iter()
        .find(|sc| first_readable.is_some_and(|f| f.path == sc.path) && sc.objects > 0.0);
    let best = first_usable.or(richest);
    let Some(best) = best.filter(|_| !readable.iter().all(|sc| sc.objects == 0.0)) else {
        let detail = if best.is_none() {
            format!(
                "none of the {} enabled scene files could be read, so no entry scene can be named",
                enabled.len()
            )
        } else {
            format!(
                "every one of the {} enabled scenes holds 0 GameObjects — there is nothing to open",
                enabled.len()
            )
        };
        return Ok(SceneHygieneReport {
            measurable: true,
            other_enabled: enabled.len(),
            enabled,
            unreadable,
            refusal: Some(SceneHygieneRefusal {
                kind: SceneHygieneRefusalKind::EntryUnidentifiable,
                detail,
            }),
            ..SceneHygieneReport::default()
        });
    };

    let entry_tied = readable
        .iter()
        .filter(|s| s.objects == best.objects && s.path != best.path)
        .map(|s| s.path.clone())
        .collect();

    let others: Vec<&HygieneScene> = enabled.iter().filter(|s| s.path != best.path).collect();
    let mut scaffolding = Vec::new();
    for scene in &others {
        if is_scaffolding_name(basename(&scene.path))?
            || scene.objects.is_some_and(|n| n < MIN_GAME_OBJECTS)
        {
            scaffolding.push((*scene).clone());
        }
    }
    let scaffolding_paths: HashSet<&str> = scaffolding.iter().map(|s| s.path.as_str()).collect();
    let unclassified = others
        .iter()
        .filter(|s| !scaffolding_paths.contains(s.path.as_str()) && s.objects.is_some())
        .map(|s| (*s).clone())
        .collect();

    Ok(SceneHygieneReport {
        measurable: true,
        note: None,
        entry: Some(best.clone()),
        richest: richest.filter(|r| r.path != best.path).cloned(),
        build_opens_instead: first_readable
            .filter(|f| f.path != best.path)
            .map(|f| CountedScene {
                path: f.path.clone(),
                objects: f.objects.unwrap_or(0.0),
            }),
        entry_tied,
        other_enabled: others.len(),
        scaffolding,
        unclassified,
        unreadable,
        refusal: None,
        enabled,
    })
}

/// Names, capped and said to be capped.
fn name_list(scenes: &[HygieneScene]) -> String {
    const LIMIT: usize = 12;
    let shown: Vec<String> = scenes
        .iter()
        .take(LIMIT)
        .map(|s| format!("`{}`", basename(&s.path)))
        .collect();
    let hidden = scenes.len() - shown.len();
    let shown = shown.join(", ");
    if hidden > 0 {
        format!("{shown} (+{hidden} more)")
    } else {
        shown
    }
}

/// The "How to run it" block of the delivery report.
pub fn render_scene_hygiene(report: &SceneHygieneReport) -> String {
    use sb_js::number::number_to_string as n;

    if !report.measurable {
        return format!(
            "**How to run it**\n- Which scene to open could not be measured: {}.",
            report.note.as_deref().unwrap_or("no reason recorded")
        );
    }
    if let Some(refusal) = &report.refusal {
        return format!(
            "**How to run it**\n- ⚠️ NO ENTRY SCENE: {}.",
            refusal.detail
        );
    }
    let mut lines = vec!["**How to run it**".to_owned()];
    let entry = report.entry.as_ref();
    if let Some(entry) = entry {
        lines.push(format!(
            "- Open `{}` and press Play — it is the FIRST enabled scene, the one a built player loads ({} objects).",
            entry.path,
            n(entry.objects)
        ));
        if let Some(opens) = &report.build_opens_instead {
            lines.push(format!(
                "- ⚠️ Build Settings opens `{}` FIRST ({} objects) — \
                 that is what a player gets; fix its order or its contents.",
                basename(&opens.path),
                n(opens.objects)
            ));
        }
        if let Some(richest) = &report.richest {
            lines.push(format!(
                "- ⚠️ `{}` holds more ({} objects) but is NOT what the build opens — \
                 if that is the game, move it to the top of Build Settings.",
                basename(&richest.path),
                n(richest.objects)
            ));
        }
    }
    if !report.entry_tied.is_empty() {
        let tied: Vec<String> = report
            .entry_tied
            .iter()
            .map(|p| format!("`{}`", basename(p)))
            .collect();
        lines.push(format!(
            "- {} enabled scenes tie at {} objects ({}), so \"the richest scene\" does not settle it on its own.",
            report.entry_tied.len() + 1,
            n(entry.map_or(0.0, |e| e.objects)),
            tied.join(", ")
        ));
    }
    if report.other_enabled > 0 {
        let mut line = format!(
            "- {} other scenes are enabled in Build Settings",
            report.other_enabled
        );
        if !report.scaffolding.is_empty() {
            line += &format!(
                "; {} of them match the shape of verification scaffolding \
                 (name, or fewer than {} GameObjects): {}",
                report.scaffolding.len(),
                n(MIN_GAME_OBJECTS),
                name_list(&report.scaffolding)
            );
        }
        if !report.unclassified.is_empty() {
            line += &format!(
                "; {} match neither rule and are NOT called scaffolding: {}",
                report.unclassified.len(),
                name_list(&report.unclassified)
            );
        }
        if !report.unreadable.is_empty() {
            line += &format!(
                "; {} could not be read and were classified as neither",
                report.unreadable.len()
            );
        }
        line += ". Removing them from Build Settings is a decision for you — this system does not delete scenes.";
        lines.push(line);
    }
    lines.join("\n")
}
