//! The project tree: build scenes, module registration, settings, packages, audio and builds.

use std::collections::{HashMap, HashSet};

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::csharp_census::{
    Code, Declared, SKIP_DIRS, framework_kind, guid_of_meta, in_framework_copy, read_text,
    report_path, scan_game_code, walk_files,
};
use super::js::{ScoreError, exec, group, lossy, match_all, regex, units};
use super::sqlite_ro::{cwd, exists, node_message, resolve};

const AUDIO_EXT: &str = r"\.(wav|ogg|mp3|aif|aiff|flac)$";
const YAML_EXT: &str = r"\.(unity|prefab|asset|controller|overrideController|playable|mixer)$";

/// What `headCommitMs` answers.
pub enum Head {
    Ms(f64),
    Cause(String),
}

/// The time of the checkout's HEAD commit.
#[must_use]
pub fn head_commit_ms(brain_root: &str) -> Head {
    let args = ["-C", brain_root, "log", "-1", "--format=%ct"];
    let failed = |why: &str| Head::Cause(format!("HEAD of {brain_root} could not be read ({why})"));
    // The message's first line is all that is shown of it.
    let command = format!("Command failed: git {}", args.join(" "));
    let first_line = command.split('\n').next().unwrap_or_default();
    let output = std::process::Command::new("git")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let output = match output {
        Ok(output) => output,
        Err(e) => return failed(&format!("spawnSync git {}", sb_log::node_fs::code(&e))),
    };
    if !output.status.success() {
        return failed(first_line);
    }
    let out = String::from_utf8_lossy(&output.stdout);
    let seconds = sb_js::number::to_number(sb_js::trim(&out));
    if seconds.is_finite() && seconds > 0.0 {
        Head::Ms(seconds * 1000.0)
    } else {
        Head::Cause(format!("git printed no commit time for {brain_root}"))
    }
}

#[derive(Clone, Debug)]
pub struct Scene {
    pub enabled: bool,
    pub path: String,
}

fn build_scenes(project: &str) -> Result<Option<Vec<Scene>>, ScoreError> {
    let file = sb_js::path::join(&[project, "ProjectSettings", "EditorBuildSettings.asset"]);
    let Some(text) = read_text(&file, None) else {
        return Ok(None);
    };
    let text = units(&text);
    let re = regex(r"-\s*enabled:\s*(\d)\s*\n\s*path:\s*(\S+)", "g")?;
    Ok(Some(
        match_all(&re, &text)?
            .iter()
            .map(|m| Scene {
                enabled: lossy(group(m, &text, 1).units()) == "1",
                path: lossy(group(m, &text, 2).units()),
            })
            .collect(),
    ))
}

/// Which `ModuleConfig` subclasses an enabled build scene's bootstrapper lists.
pub enum Registration {
    Cause(&'static str),
    Listed {
        listed: Vec<JsString>,
        not_listed: Vec<String>,
    },
}

/// `text.split(/(?=_config:)/).slice(1)`.
fn config_entries(text: &str) -> Vec<&str> {
    let starts: Vec<usize> = text
        .match_indices("_config:")
        .map(|(at, _)| at)
        .filter(|&at| at > 0)
        .collect();
    starts
        .iter()
        .enumerate()
        .filter_map(|(i, &from)| match starts.get(i + 1) {
            Some(&to) => text.get(from..to),
            None => text.get(from..),
        })
        .collect()
}

fn module_registration(
    project: &str,
    assets: &str,
    module_configs: &[Declared],
    scenes: Option<&[Scene]>,
) -> Result<Registration, ScoreError> {
    let Some(scenes) = scenes else {
        return Ok(Registration::Cause(
            "ProjectSettings/EditorBuildSettings.asset not found",
        ));
    };
    let mut guid_re = regex(r"^guid:\s*([0-9a-f]{32})", "m")?;
    let mut guid_to_path: HashMap<String, String> = HashMap::new();
    for meta in walk_files(assets, &SKIP_DIRS) {
        let Some(asset) = meta.strip_suffix(".meta") else {
            continue;
        };
        let Some(text) = read_text(&meta, Some(600)) else {
            continue;
        };
        let text = units(&text);
        if let Some(m) = exec(&mut guid_re, &text)? {
            guid_to_path.insert(lossy(group(&m, &text, 1).units()), asset.to_owned());
        }
    }
    let mut script_guid_to_class: HashMap<String, String> = HashMap::new();
    for mc in module_configs {
        if let Some(guid) = guid_of_meta(&sb_js::path::join(&[assets, &mc.file]))? {
            script_guid_to_class.insert(guid, mc.name.clone());
        }
    }
    let mut script_re = regex(
        r"m_Script:\s*\{fileID:\s*11500000,\s*guid:\s*([0-9a-f]{32})",
        "",
    )?;
    let mut asset_guid_to_class: HashMap<String, String> = HashMap::new();
    for (guid, path) in &guid_to_path {
        if !path.ends_with(".asset") {
            continue;
        }
        let text = units(&read_text(path, Some(4000)).unwrap_or_default());
        if let Some(m) = exec(&mut script_re, &text)?
            && let Some(class) = script_guid_to_class.get(&lossy(group(&m, &text, 1).units()))
        {
            asset_guid_to_class.insert(guid.clone(), class.clone());
        }
    }
    let game_config = regex(
        r"_gameConfig:\s*\{fileID:\s*-?\d+,\s*guid:\s*([0-9a-f]{32})",
        "g",
    )?;
    let mut entry_ref = regex(
        r"^_config:\s*\{fileID:\s*-?\d+,\s*guid:\s*([0-9a-f]{32})",
        "",
    )?;
    let mut disabled = regex(r"_enabled:\s*0\b", "")?;
    let mut listed: HashSet<String> = HashSet::new();
    for scene in scenes.iter().filter(|s| s.enabled) {
        let Some(text) = read_text(&sb_js::path::join(&[project, &scene.path]), None) else {
            continue;
        };
        let text = units(&text);
        for g in match_all(&game_config, &text)? {
            let guid = lossy(group(&g, &text, 1).units());
            let config = guid_to_path
                .get(&guid)
                .and_then(|path| read_text(path, None))
                .unwrap_or_default();
            for entry in config_entries(&config) {
                let entry = units(entry);
                let Some(found) = exec(&mut entry_ref, &entry)? else {
                    continue;
                };
                if exec(&mut disabled, &entry)?.is_some() {
                    continue;
                }
                let guid = lossy(group(&found, &entry, 1).units());
                if let Some(class) = asset_guid_to_class.get(&guid) {
                    listed.insert(class.clone());
                }
            }
        }
    }
    let mut not_listed: Vec<String> = module_configs
        .iter()
        .map(|m| m.name.clone())
        .filter(|n| !listed.contains(n))
        .collect();
    not_listed.sort_by(|a, b| sb_js::cmp16(a, b));
    let mut listed: Vec<String> = listed.into_iter().collect();
    listed.sort_by(|a, b| sb_js::cmp16(a, b));
    Ok(Registration::Listed {
        listed: listed.iter().map(|s| JsString::from(s.as_str())).collect(),
        not_listed,
    })
}

/// The four auto-rotation allowances, `None` where the file holds none.
#[derive(Clone, Copy, Debug, Default)]
pub struct Autorotate {
    pub portrait: Option<f64>,
    pub portrait_upside_down: Option<f64>,
    pub landscape_right: Option<f64>,
    pub landscape_left: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Orientation {
    /// "portrait", "landscape", "any" or "none"; `None` with `why` when the file does not say.
    pub value: Option<&'static str>,
    pub why: Option<String>,
    pub detail: Option<String>,
}

impl Orientation {
    fn known(value: &'static str, detail: String) -> Self {
        Orientation {
            value: Some(value),
            why: None,
            detail: Some(detail),
        }
    }

    fn unknown(why: String) -> Self {
        Orientation {
            value: None,
            why: Some(why),
            detail: None,
        }
    }

    #[must_use]
    pub fn json(&self) -> Value {
        let mut out = Object::new();
        out.insert("value", self.value.map_or(Value::Null, Value::from));
        if let Some(why) = &self.why {
            out.insert("why", why.as_str());
        }
        if let Some(detail) = &self.detail {
            out.insert("detail", detail.as_str());
        }
        Value::Object(out)
    }
}

/// `screenOrientationOf`: Unity's `UIOrientation`, and under auto-rotation the allowances.
#[must_use]
pub fn screen_orientation_of(code: Option<f64>, autorotate: Autorotate) -> Orientation {
    let Some(code) = code else {
        return Orientation::unknown(
            "defaultScreenOrientation is not in ProjectSettings.asset".to_owned(),
        );
    };
    let shown = sb_js::number::number_to_string(code);
    let numbered = format!("defaultScreenOrientation {shown}");
    if code == 0.0 || code == 1.0 {
        return Orientation::known("portrait", numbered);
    }
    if code == 2.0 || code == 3.0 {
        return Orientation::known("landscape", numbered);
    }
    if code != 4.0 {
        return Orientation::unknown(format!("{numbered} is no orientation Unity defines"));
    }
    let allowed = |v: Option<f64>| v.unwrap_or(1.0) != 0.0;
    let portrait = allowed(autorotate.portrait) || allowed(autorotate.portrait_upside_down);
    let landscape = allowed(autorotate.landscape_right) || allowed(autorotate.landscape_left);
    let (value, allowing) = match (portrait, landscape) {
        (true, true) => ("any", "portrait and landscape rotations"),
        (true, false) => ("portrait", "portrait rotations only"),
        (false, true) => ("landscape", "landscape rotations only"),
        (false, false) => ("none", "no rotation"),
    };
    Orientation::known(
        value,
        format!("auto-rotation (defaultScreenOrientation 4) allowing {allowing}"),
    )
}

#[derive(Clone, Debug)]
pub struct Settings {
    /// `ProjectSettings.asset` was read; the fields below it are set only then.
    pub found: bool,
    pub orientation_code: Option<f64>,
    pub orientation: Orientation,
    pub product_name: bool,
    pub company_name: bool,
    pub bundle_id: bool,
    pub graphics_found: bool,
    pub graphics_pipeline: bool,
    pub quality_found: bool,
    pub quality_levels: usize,
    pub quality_with_pipeline: usize,
}

fn read_settings(project: &str) -> Result<Settings, ScoreError> {
    let read = |name: &str| {
        read_text(
            &sb_js::path::join(&[project, "ProjectSettings", name]),
            None,
        )
        .map(|t| units(&t))
    };
    let ps = read("ProjectSettings.asset");
    let graphics = read("GraphicsSettings.asset");
    let quality = read("QualitySettings.asset");
    let mut out = Settings {
        found: ps.is_some(),
        orientation_code: None,
        orientation: screen_orientation_of(None, Autorotate::default()),
        product_name: false,
        company_name: false,
        bundle_id: false,
        graphics_found: graphics.is_some(),
        graphics_pipeline: false,
        quality_found: quality.is_some(),
        quality_levels: 0,
        quality_with_pipeline: 0,
    };
    if let Some(ps) = &ps {
        let num = |key: &str| -> Result<Option<f64>, ScoreError> {
            let mut re = regex(&format!(r"^\s*{key}:\s*(\d+)"), "m")?;
            Ok(exec(&mut re, ps)?
                .map(|m| sb_js::number::to_number(&lossy(group(&m, ps, 1).units()))))
        };
        let str_of = |key: &str| -> Result<String, ScoreError> {
            let mut re = regex(&format!(r"^\s*{key}:[ \t]*(.*)$"), "m")?;
            let value = exec(&mut re, ps)?.map(|m| lossy(group(&m, ps, 1).units()));
            Ok(sb_js::trim(&value.unwrap_or_default()).to_owned())
        };
        let code = num("defaultScreenOrientation")?;
        let autorotate = Autorotate {
            portrait: num("allowedAutorotateToPortrait")?,
            portrait_upside_down: num("allowedAutorotateToPortraitUpsideDown")?,
            landscape_right: num("allowedAutorotateToLandscapeRight")?,
            landscape_left: num("allowedAutorotateToLandscapeLeft")?,
        };
        out.orientation_code = code;
        out.orientation = screen_orientation_of(code, autorotate);
        out.product_name = !str_of("productName")?.is_empty();
        let company = str_of("companyName")?;
        out.company_name = !company.is_empty() && company != "DefaultCompany";
        let mut block = regex(
            r"^\s*applicationIdentifier:[ \t]*(\{\})?[ \t]*\n((?:[ \t]{4,}\S.*\n?)*)",
            "m",
        )?;
        let ids = match exec(&mut block, ps)? {
            Some(m) if m.get(1).is_none() => {
                let lines = group(&m, ps, 2).into_units();
                match_all(&regex(r":\s*(\S+)", "g")?, &lines)?
                    .iter()
                    .map(|id| group(id, &lines, 1).into_units())
                    .collect()
            }
            _ => Vec::new(),
        };
        let mut placeholder = regex(r"DefaultCompany|com\.Company\.ProductName", "")?;
        for id in ids {
            if id.contains(&u16::from(b'.')) && exec(&mut placeholder, &id)?.is_none() {
                out.bundle_id = true;
                break;
            }
        }
    }
    let file_id = |text: &[u16], m: &sb_js::jsre::Match| {
        sb_js::number::to_number(&lossy(group(m, text, 1).units()))
    };
    if let Some(graphics) = &graphics {
        let mut re = regex(
            r"m_(?:CustomRenderPipeline|DefaultRenderPipeline):\s*\{fileID:\s*(-?\d+)",
            "",
        )?;
        out.graphics_pipeline =
            exec(&mut re, graphics)?.is_some_and(|m| file_id(graphics, &m) != 0.0);
    }
    if let Some(quality) = &quality {
        let re = regex(r"customRenderPipeline:\s*\{fileID:\s*(-?\d+)", "g")?;
        let levels = match_all(&re, quality)?;
        out.quality_levels = levels.len();
        out.quality_with_pipeline = levels.iter().filter(|m| file_id(quality, m) != 0.0).count();
    }
    Ok(out)
}

/// The scriptable render pipelines Unity ships as packages, by the name the spec readers use.
pub const RENDER_PIPELINE_PACKAGES: [(&str, &str); 2] = [
    ("urp", "com.unity.render-pipelines.universal"),
    ("hdrp", "com.unity.render-pipelines.high-definition"),
];

/// The framework folders found under Packages and Assets.
#[derive(Clone, Debug, Default)]
pub struct FrameworkDirs {
    pub core: Vec<String>,
    pub modules: Vec<String>,
    pub mcp: Vec<String>,
}

impl FrameworkDirs {
    pub fn all(&self) -> impl Iterator<Item = &String> {
        self.core.iter().chain(&self.modules).chain(&self.mcp)
    }
}

#[derive(Clone, Debug)]
pub struct Packages {
    pub dirs: FrameworkDirs,
    pub modules_installed: bool,
    pub manifest_found: bool,
    pub render_pipelines: Vec<&'static str>,
}

fn visit(dir: &str, depth: usize, dirs: &mut FrameworkDirs) -> Result<(), ScoreError> {
    if depth > 3 {
        return Ok(());
    }
    let Ok(entries) = sb_js::dir::read_dir_sorted(dir) else {
        return Ok(());
    };
    for e in entries {
        if e.kind != sb_js::dir::Kind::Directory || SKIP_DIRS.contains(&e.name.as_str()) {
            continue;
        }
        let path = sb_js::path::join(&[dir, &e.name]);
        match framework_kind(&e.name)?.as_deref() {
            Some("core") => dirs.core.push(path),
            Some("modules") => dirs.modules.push(path),
            Some("mcp") => dirs.mcp.push(path),
            _ => visit(&path, depth + 1, dirs)?,
        }
    }
    Ok(())
}

fn packages_state(project: &str) -> Result<Packages, ScoreError> {
    let manifest_text = read_text(
        &sb_js::path::join(&[project, "Packages", "manifest.json"]),
        None,
    );
    let manifest = units(manifest_text.as_deref().unwrap_or_default());
    let mut dirs = FrameworkDirs::default();
    visit(&sb_js::path::join(&[project, "Packages"]), 0, &mut dirs)?;
    visit(&sb_js::path::join(&[project, "Assets"]), 2, &mut dirs)?;
    let mut installed = regex(r#""com\.strada\.modules[^"]*"\s*:"#, "i")?;
    let modules_installed = !dirs.modules.is_empty() || exec(&mut installed, &manifest)?.is_some();
    let mut render_pipelines = Vec::new();
    for (name, id) in RENDER_PIPELINE_PACKAGES {
        let mut re = regex(&format!("\"{}\"\\s*:", id.replace('.', "\\.")), "")?;
        if exec(&mut re, &manifest)?.is_some() {
            render_pipelines.push(name);
        }
    }
    Ok(Packages {
        dirs,
        modules_installed,
        manifest_found: manifest_text.is_some(),
        render_pipelines,
    })
}

#[derive(Clone, Debug)]
pub struct Audio {
    pub clips: usize,
    pub unreferenced: Vec<String>,
}

fn audio_state(assets: &str) -> Result<Audio, ScoreError> {
    let files = walk_files(assets, &SKIP_DIRS);
    let mut audio = regex(AUDIO_EXT, "i")?;
    let mut yaml = regex(YAML_EXT, "i")?;
    let relative = |f: &str| report_path(&sb_js::path::relative(assets, f, cwd));
    // The game's clips; a framework copy's own sounds are not its to reference.
    let mut clips = Vec::new();
    for f in &files {
        if exec(&mut audio, &units(f))?.is_some() && !in_framework_copy(&relative(f))? {
            clips.push(f);
        }
    }
    let guid = regex(r"guid:\s*([0-9a-f]{32})", "g")?;
    let mut referenced: HashSet<String> = HashSet::new();
    for f in &files {
        if exec(&mut yaml, &units(f))?.is_none() {
            continue;
        }
        let text = units(&read_text(f, None).unwrap_or_default());
        for m in match_all(&guid, &text)? {
            referenced.insert(lossy(group(&m, &text, 1).units()));
        }
    }
    // A clip under Resources/ is loaded by name; nothing in YAML names it.
    let mut unreferenced = Vec::new();
    for c in &clips {
        if report_path(c).split('/').any(|part| part == "Resources") {
            continue;
        }
        if !referenced.contains(&guid_of_meta(c)?.unwrap_or_default()) {
            unreferenced.push(relative(c));
        }
    }
    Ok(Audio {
        clips: clips.len(),
        unreferenced,
    })
}

#[derive(Clone, Debug)]
pub struct Builds {
    pub dir: Option<String>,
    pub entries: usize,
}

fn builds_state(project: &str) -> Builds {
    for name in ["Builds", "Build"] {
        let dir = sb_js::path::join(&[project, name]);
        // Absent, or not a folder.
        let Ok(entries) = sb_js::dir::read_dir_sorted(&dir) else {
            continue;
        };
        let entries = entries.iter().filter(|e| !e.name.starts_with('.')).count();
        if entries > 0 {
            return Builds {
                dir: Some(dir),
                entries,
            };
        }
    }
    Builds {
        dir: None,
        entries: 0,
    }
}

/// What `scanProject` read of a project that has an Assets folder.
pub struct Scanned {
    pub code: Code,
    pub scenes: Option<Vec<Scene>>,
    pub registration: Registration,
    pub settings: Settings,
    pub packages: Packages,
    pub audio: Audio,
    pub builds: Builds,
}

pub struct Project {
    pub project: String,
    pub scanned: Result<Box<Scanned>, String>,
}

pub fn scan_project(project_path: &str) -> Result<Project, ScoreError> {
    let project = resolve(project_path);
    let assets = sb_js::path::join(&[&project, "Assets"]);
    let is_dir = exists(&assets)
        && std::fs::metadata(sb_js::path::named(&assets))
            .map_err(|e| {
                ScoreError::thrown("Error", node_message(&e, &format!("stat '{assets}'")))
            })?
            .is_dir();
    if !is_dir {
        let cause = format!("no Assets folder under {project}");
        return Ok(Project {
            project,
            scanned: Err(cause),
        });
    }
    let code = scan_game_code(&assets)?;
    let scenes = build_scenes(&project)?;
    let registration =
        module_registration(&project, &assets, &code.module_configs, scenes.as_deref())?;
    let scanned = Scanned {
        registration,
        settings: read_settings(&project)?,
        packages: packages_state(&project)?,
        audio: audio_state(&assets)?,
        builds: builds_state(&project),
        code,
        scenes,
    };
    Ok(Project {
        project,
        scanned: Ok(Box::new(scanned)),
    })
}
