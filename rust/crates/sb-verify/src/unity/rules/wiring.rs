//! `assessSceneWiring`: does a scene exist, is there an asset for each config class, is a
//! bootstrapper wired to one.

use std::collections::{HashMap, HashSet};

use sb_js::{JsError, Regex};

use crate::re::group;
use crate::text::{basename_without, join};
use crate::unity::project_fs::{DefaultSceneIo, SceneWiringIo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProblemKind {
    NoScene,
    MissingConfigAsset,
    NoBootstrapper,
    UnwiredBootstrapper,
}

impl ProblemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoScene => "no-scene",
            Self::MissingConfigAsset => "missing-config-asset",
            Self::NoBootstrapper => "no-bootstrapper",
            Self::UnwiredBootstrapper => "unwired-bootstrapper",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneWiringProblem {
    pub kind: ProblemKind,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneWiringReport {
    pub wired: bool,
    pub scenes: Vec<String>,
    pub config_classes: Vec<String>,
    pub config_assets: Vec<String>,
    pub problems: Vec<SceneWiringProblem>,
}

fn problem(kind: ProblemKind, detail: impl Into<String>) -> SceneWiringProblem {
    SceneWiringProblem {
        kind,
        detail: detail.into(),
    }
}

/// A serialized object reference that is actually null: `{fileID: 0}`.
fn reference_is_null(scene_text: &str, field_name: &str) -> Result<Option<bool>, JsError> {
    let mut re = Regex::new(&format!(r"{field_name}:\s*\{{fileID:\s*(-?\d+)"), "")?;
    Ok(re
        .exec(scene_text)?
        .map(|m| group(&m, 1).as_deref() == Some("0")))
}

/// An abstract `ModuleConfig` has no asset by definition.
fn declares_abstract_config(path: &str, io: &dyn SceneWiringIo) -> bool {
    // Unreadable: no evidence that it is abstract.
    io.read_file(path).is_ok_and(|text| {
        re!(r"\babstract\s+(partial\s+)?class\b", "")
            .test(&text)
            .unwrap_or(false)
    })
}

/// The guid Unity assigned to a script, from its .meta sidecar.
fn script_guid(path: &str, io: &dyn SceneWiringIo) -> Option<String> {
    let text = io.read_file(&format!("{path}.meta")).ok()?;
    re!(r"^guid:\s*([0-9a-f]{32})\s*$", "m").group(&text).ok()?
}

/// Config classes that some asset in the project is an instance of.
fn classes_with_an_asset(
    files: &[String],
    config_classes: &[String],
    io: &dyn SceneWiringIo,
) -> Result<HashSet<String>, JsError> {
    let mut by_guid = HashMap::new();
    for class in config_classes {
        if let Some(guid) = script_guid(class, io) {
            by_guid.insert(guid, basename_without(class, ".cs").to_owned());
        }
    }
    let mut found = HashSet::new();
    if by_guid.is_empty() {
        return Ok(found);
    }
    for asset in files.iter().filter(|f| f.ends_with(".asset")) {
        let Ok(text) = io.read_file(asset) else {
            continue;
        };
        let guid = re!(r"m_Script:\s*\{[^}]*\bguid:\s*([0-9a-f]{32})", "i").group(&text)?;
        if let Some(class) = guid.and_then(|g| by_guid.get(&g)) {
            found.insert(class.clone());
        }
    }
    Ok(found)
}

fn is_wiring_file(f: &str) -> bool {
    re!(r"\.(?:unity|asset)$", "iu").test(f).unwrap_or(false) || f.ends_with("ModuleConfig.cs")
}

pub fn assess_scene_wiring(
    project_path: &str,
    io: Option<&dyn SceneWiringIo>,
) -> Result<SceneWiringReport, JsError> {
    let io = io.unwrap_or(&DefaultSceneIo);
    let assets_root = join(&[project_path, "Assets"]);
    let mut problems = Vec::new();

    if !io.exists(&assets_root) {
        return Ok(SceneWiringReport {
            wired: false,
            problems: vec![problem(
                ProblemKind::NoScene,
                "the project has no Assets directory",
            )],
            ..SceneWiringReport::default()
        });
    }

    let files = io.list_files(&assets_root, Some(&is_wiring_file));
    let ending = |suffix: &str| -> Vec<String> {
        files
            .iter()
            .filter(|f| f.ends_with(suffix))
            .cloned()
            .collect()
    };
    let scenes = ending(".unity");
    let config_classes = ending("ModuleConfig.cs");
    let config_assets = ending("ModuleConfig.asset");

    if scenes.is_empty() {
        problems.push(problem(
            ProblemKind::NoScene,
            "no .unity scene was produced — code without a scene is a library, not a game",
        ));
    }

    // A generated ModuleConfig CLASS does nothing until an ASSET exists for it.
    let asset_names: HashSet<&str> = config_assets
        .iter()
        .map(|a| basename_without(a, ".asset"))
        .collect();
    // By guid first, because that is what Unity uses; the name rule stays as a fallback.
    let backed = classes_with_an_asset(&files, &config_classes, io)?;
    for class in &config_classes {
        let name = basename_without(class, ".cs");
        // A class under a Tests/ root is a double or a fixture.
        if re!(r"\/Tests?\/", "i").test(&class.replace('\\', "/"))? {
            continue;
        }
        if declares_abstract_config(class, io) {
            continue;
        }
        if !backed.contains(name) && !asset_names.contains(name) {
            problems.push(problem(
                ProblemKind::MissingConfigAsset,
                format!(
                    "{name}.cs has no {name}.asset — the class exists but nothing references it"
                ),
            ));
        }
    }

    let mut saw_bootstrapper = false;
    for scene in &scenes {
        let Ok(text) = io.read_file(scene) else {
            continue;
        };
        if !text.contains("_gameConfig") {
            continue;
        }
        saw_bootstrapper = true;
        if reference_is_null(&text, "_gameConfig")? == Some(true) {
            problems.push(problem(
                ProblemKind::UnwiredBootstrapper,
                format!(
                    "{}: GameBootstrapper._gameConfig is {{fileID: 0}} — assigned to nothing",
                    sb_js::path::basename(scene)
                ),
            ));
        }
    }

    if !scenes.is_empty() && !saw_bootstrapper {
        problems.push(problem(
            ProblemKind::NoBootstrapper,
            "no scene contains a GameBootstrapper — nothing will start the modules",
        ));
    }

    Ok(SceneWiringReport {
        wired: problems.is_empty(),
        scenes,
        config_classes,
        config_assets,
        problems,
    })
}
