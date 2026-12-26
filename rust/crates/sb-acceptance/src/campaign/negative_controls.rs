//! `campaign/negative-controls.ts`: break the delivered project as it is read — never on disk —
//! and require the same measurement to refuse it.

use std::cell::Cell;

use sb_js::{JsError, JsString, path};
use sb_verify::agents::autonomy::asset_provenance::AudioClipMeasure;
use sb_verify::agents::autonomy::built_as_specified::{
    AssessOptions, BuiltAsSpecifiedIo, DefaultBuiltAsSpecifiedIo, PngGrade,
    assess_built_as_specified,
};
use sb_verify::unity::project_fs::{Matcher, SceneWiringIo};
use sb_verify::unity::rules::services::assess_unregistered_services;

use super::project_identity::{
    PROJECT_SETTINGS_PATH, identity_answers_spec, read_project_identity,
};

#[derive(Clone, Debug, PartialEq)]
pub struct NegativeControl {
    /// The gate under test.
    pub gate: String,
    /// What was broken, in the words of the defect it imitates.
    pub defect: String,
    /// True when the measurement refused the broken project.
    pub fired: bool,
    /// Why it could not run, when it could not.
    pub skipped: Option<String>,
    /// What the measurement said — its refusal, or its silence.
    pub detail: JsString,
}

fn control(gate: &str, defect: &str, fired: bool, detail: impl Into<JsString>) -> NegativeControl {
    NegativeControl {
        gate: gate.to_owned(),
        defect: defect.to_owned(),
        fired,
        skipped: None,
        detail: detail.into(),
    }
}

fn skipped(gate: &str, defect: &str, why: String, detail: impl Into<JsString>) -> NegativeControl {
    NegativeControl {
        skipped: Some(why),
        ..control(gate, defect, false, detail)
    }
}

/// Does any scene under Assets instantiate a prefab?
fn places_any_prefab(project_root: &str, io: &dyn BuiltAsSpecifiedIo) -> Result<bool, JsError> {
    let assets = path::join(&[project_root, "Assets"]);
    if !io.exists(&assets) {
        return Ok(false);
    }
    for scene in io.list_files(&assets, Some(&|f: &str| f.ends_with(".unity"))) {
        match io.read_file(&scene) {
            // Unreadable scene: it may hold one.
            Err(_) => return Ok(true),
            Ok(text) => {
                // A match that runs out of stack is caught like a failed read.
                if re!(r"^\s*m_SourcePrefab:", "mu")
                    .test(&text)
                    .unwrap_or(true)
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// Answers with `rewrite`'s text for the files it names, and the real file otherwise.
struct Rewritten<'a> {
    base: &'a dyn BuiltAsSpecifiedIo,
    rewrite: &'a dyn Fn(&str, &str) -> Option<String>,
}

impl SceneWiringIo for Rewritten<'_> {
    fn list_files(&self, dir: &str, matches: Option<&Matcher<'_>>) -> Vec<String> {
        self.base.list_files(dir, matches)
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        let real = self.base.read_file(path)?;
        Ok((self.rewrite)(path, &real).unwrap_or(real))
    }

    fn exists(&self, path: &str) -> bool {
        self.base.exists(path)
    }
}

impl BuiltAsSpecifiedIo for Rewritten<'_> {
    fn classify_png(&self, abs_path: &str) -> PngGrade {
        self.base.classify_png(abs_path)
    }

    fn measure_audio_clip(&self, abs_path: &str) -> AudioClipMeasure {
        self.base.measure_audio_clip(abs_path)
    }

    fn is_procedural_mesh(&self, abs_path: &str) -> bool {
        self.base.is_procedural_mesh(abs_path)
    }
}

/// Every line of a Unity scene that instantiates a prefab, removed.
fn scene_without_prefabs(text: &str) -> Result<String, JsError> {
    let source = re!(r"^\s*m_SourcePrefab:", "u");
    let instance = re!(r"^PrefabInstance:", "u");
    let mut kept = Vec::new();
    for line in text.split('\n') {
        if !source.test(line)? && !instance.test(line)? {
            kept.push(line);
        }
    }
    Ok(kept.join("\n"))
}

const BUILT: &str = "built as specified";
const EMPTY_SHIPPED: &str = "a shipped scene that places nothing";
const PREFABS_GONE: &str = "every prefab instance removed from every shipped scene";
const UNPROVEN: &str = "a control over an unmeasurable project would prove nothing";
const DID_NOT_RUN: &str =
    "the structural gate's other readings still stand; this control did not run";

/// The structural gate: a shipped scene that places nothing.
fn structural_control(
    project_root: &str,
    io: &dyn BuiltAsSpecifiedIo,
) -> Result<NegativeControl, JsError> {
    let options = AssessOptions::default();
    let unmeasurable = |why: &str| format!("the project could not be measured as it is ({why})");
    let live = match assess_built_as_specified(project_root, Some(io), &options) {
        Ok(live) => live,
        Err(e) => {
            return Ok(skipped(
                BUILT,
                EMPTY_SHIPPED,
                unmeasurable(&e.message),
                UNPROVEN,
            ));
        }
    };
    if !live.measured {
        let why = live.incomplete.join("; ");
        let why = if why.is_empty() {
            "no reason given"
        } else {
            &why
        };
        return Ok(skipped(BUILT, EMPTY_SHIPPED, unmeasurable(why), UNPROVEN));
    }
    if let Some(refusal) = &live.refusal {
        return Ok(skipped(
            BUILT,
            EMPTY_SHIPPED,
            "the project is ALREADY refused, so breaking it further measures nothing".to_owned(),
            JsString::from(refusal.as_str()).slice(0, Some(160)),
        ));
    }
    if live.shipped_scenes.is_empty() {
        return Ok(skipped(
            BUILT,
            PREFABS_GONE,
            "no scene is enabled in the build, so this project ships no scene to break".to_owned(),
            DID_NOT_RUN,
        ));
    }
    if !places_any_prefab(project_root, io)? {
        return Ok(skipped(
            BUILT,
            PREFABS_GONE,
            "no scene in this project instantiates a prefab, so there is nothing to remove"
                .to_owned(),
            DID_NOT_RUN,
        ));
    }
    let failed = Cell::new(false);
    let rewrite = |file: &str, text: &str| {
        if !file.ends_with(".unity") {
            return None;
        }
        match scene_without_prefabs(text) {
            Ok(text) => Some(text),
            Err(_) => {
                failed.set(true);
                None
            }
        }
    };
    let damaged = Rewritten {
        base: io,
        rewrite: &rewrite,
    };
    let broken = assess_built_as_specified(project_root, Some(&damaged), &options)
        .ok()
        .filter(|_| !failed.get());
    Ok(match broken {
        None => control(
            BUILT,
            PREFABS_GONE,
            false,
            "the measurement threw on the broken project",
        ),
        Some(broken) => match broken.refusal {
            Some(refusal) => control(BUILT, PREFABS_GONE, true, refusal.as_str()),
            None if broken.shipped_renderers > 0 => skipped(
                BUILT,
                PREFABS_GONE,
                format!(
                    "the shipped scenes still place {} renderer(s) without any prefab instance, so removing them is not the defect this gate catches here",
                    broken.shipped_renderers
                ),
                "a stronger control would have to empty the scenes themselves",
            ),
            None => control(
                BUILT,
                PREFABS_GONE,
                false,
                "the broken project ships scenes with 0 renderers and the measurement still passed",
            ),
        },
    })
}

/// The registration gate: the container told about nothing.
fn registration_control(
    project_root: &str,
    io: &dyn BuiltAsSpecifiedIo,
) -> Result<NegativeControl, JsError> {
    const GATE: &str = "service registration";
    const DEFECT: &str = "every RegisterService call removed";
    let registered = assess_unregistered_services(project_root, Some(io), None)?.len();
    let failure: Cell<bool> = Cell::new(false);
    let rewrite = |file: &str, text: &str| {
        if !file.ends_with(".cs") {
            return None;
        }
        let calls = re!(r"\bRegister(?:Service|Controller)\s*<", "gu");
        let replaced = calls.replace(text, "NotARegistration<");
        if replaced.is_err() {
            failure.set(true);
        }
        replaced.ok()
    };
    let damaged = Rewritten {
        base: io,
        rewrite: &rewrite,
    };
    let broken = assess_unregistered_services(project_root, Some(&damaged), None)?.len();
    if failure.get() {
        return Err(sb_js::JsError {
            kind: sb_js::ErrorKind::RangeError,
            message: "Maximum call stack size exceeded".to_owned(),
        });
    }
    if broken == 0 {
        return Ok(skipped(
            GATE,
            DEFECT,
            "this project declares no service class, so there is nothing to leave unregistered"
                .to_owned(),
            "no `…Service` class was found under Assets",
        ));
    }
    let detail = if broken > registered {
        format!("names {broken} unregistered service(s) where the delivery names {registered}")
    } else {
        format!("names {broken} either way — removing the registrations changed nothing it reports")
    };
    Ok(control(GATE, DEFECT, broken > registered, detail))
}

/// The identity gate: a handheld build with nobody's name on it.
fn identity_control(
    project_root: &str,
    gdd_text: Option<&str>,
    handheld: bool,
    io: &dyn BuiltAsSpecifiedIo,
) -> Result<NegativeControl, JsError> {
    const GATE: &str = "app identity";
    const DEFECT: &str = "the company name and application identifier emptied";
    if !handheld {
        return Ok(skipped(
            GATE,
            DEFECT,
            "the document asks for no handheld platform, so this gate does not refuse on identity"
                .to_owned(),
            "not applicable to this document",
        ));
    }
    let settings_name = PROJECT_SETTINGS_PATH.replacen("ProjectSettings/", "", 1);
    let emptied = read_project_identity(project_root, &|file: &str| {
        let text = io
            .read_file(file)
            .map_err(|e| format!("{}, open '{file}'", sb_log::node_fs::reason(&e)))?;
        if !file.ends_with(&settings_name) && !file.contains("ProjectSettings") {
            return Ok(text);
        }
        let company = re!(r"^(\s*companyName:).*$", "mu");
        let identifier = re!(r"^(\s*applicationIdentifier:).*$", "mu");
        company
            .replace(&text, "$1 DefaultCompany")
            .and_then(|t| identifier.replace(&t, "$1 {}"))
            .map_err(|e| e.message)
    })?;
    let verdict = identity_answers_spec(&emptied, gdd_text, true)?;
    let fired = verdict.refusal.is_some();
    let detail = verdict.refusal.unwrap_or_else(|| {
        "the measurement still passed — a nameless handheld build would have gone out".to_owned()
    });
    Ok(control(GATE, DEFECT, fired, detail.as_str()))
}

/// Run the controls over `project_root`, against the document the delivery is judged with.
/// `io` of `None` is the on-disk reader.
pub fn run_negative_controls(
    project_root: &str,
    gdd_text: Option<&str>,
    handheld: bool,
    io: Option<&dyn BuiltAsSpecifiedIo>,
) -> Result<Vec<NegativeControl>, JsError> {
    let io = io.unwrap_or(&DefaultBuiltAsSpecifiedIo);
    Ok(vec![
        structural_control(project_root, io)?,
        registration_control(project_root, io)?,
        identity_control(project_root, gdd_text, handheld, io)?,
    ])
}

/// One line per control, and a count a person can read at a glance.
pub fn describe_negative_controls(controls: &[NegativeControl]) -> Vec<JsString> {
    let ran = controls.iter().filter(|c| c.skipped.is_none()).count();
    let fired = controls
        .iter()
        .filter(|c| c.skipped.is_none() && c.fired)
        .count();
    let head = if ran == 0 {
        "Negative controls: none could run on this project — nothing here says the gates would have caught a defect".to_owned()
    } else {
        let not_applicable = if controls.len() > ran {
            format!(", {} not applicable", controls.len() - ran)
        } else {
            String::new()
        };
        format!(
            "Negative controls: {fired} of {ran} gates refused the project once it was broken on purpose{not_applicable}"
        )
    };
    let lines = controls.iter().map(|c| match &c.skipped {
        None => {
            let fired = if c.fired { "FIRED" } else { "DID NOT FIRE" };
            let mut line: Vec<u16> = format!("- {}: {fired} on {} — ", c.gate, c.defect)
                .encode_utf16()
                .collect();
            line.extend_from_slice(c.detail.slice(0, Some(140)).units());
            JsString::from_units(line)
        }
        Some(why) => JsString::from(format!("- {}: not run — {why}", c.gate)),
    });
    std::iter::once(JsString::from(head)).chain(lines).collect()
}
