//! `campaign/device-run.ts`: the device stage. A handheld design's proven build, put on an
//! emulator, a simulator or the device the owner named, launched and watched. A crash, an
//! exception or an app that quit is a defect of the game; everything the run could not reach is a
//! missing means, and is never reported as tried.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::trim_units;
use sb_js::{DepthGuard, JsError, JsString};
use sb_log::sanitize_secrets;
use sb_rt::common::path_containment::{NATIVE, PathRules, is_at_or_inside};
use sb_rt::{Task, start};

use crate::campaign::build_evidence::{PhoneBuildOutcome, PhonePlatform, PlayerBuildEvidence};
use crate::campaign::gdd_platform::{BuildTarget, asks_for_mobile, target_of_build};
use crate::campaign::model::text_enum;
use crate::campaign::producer_evidence::{
    EvidenceDecision, EvidenceKind, EvidenceMedium, EvidenceRefusal,
};

pub type MobilePlatform = PhonePlatform;

/// Where unity_install_player writes its screenshots, under `Recordings/`.
pub const DEVICE_CAPTURE_DIR: &str = "device-install";

text_enum!(
    /// `unverified`: launched, and whether it stayed up and clean is not known.
    DeviceRunStatus {
        Ran => "ran",
        Defect => "defect",
        Unverified => "unverified",
        NotTried => "not-tried",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceRunEvidence {
    pub platform: MobilePlatform,
    pub artifact_path: JsString,
    pub status: DeviceRunStatus,
    pub detail: JsString,
    /// Emulator, simulator or device, with its name and id.
    pub target: Option<JsString>,
    /// The producer's word for what the target is.
    pub target_kind: Option<JsString>,
    /// What ran is a simulator export built for this trial.
    pub on_simulator_export: Option<bool>,
    /// The campaign chose this platform.
    pub chosen_platform: Option<bool>,
    /// The build installed was made as a simulator export.
    pub simulator_sdk: Option<bool>,
    pub watched_seconds: Option<f64>,
    /// Relative to the project root.
    pub screenshot: Option<JsString>,
    /// The crash and exception lines.
    pub lines: Option<Vec<JsString>>,
    pub note: Option<JsString>,
}

/// What the server answered to one install. `unavailable`: there was nothing to ask.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstallAnswer {
    pub content: JsString,
    pub receipt: Option<JsString>,
    pub unavailable: Option<bool>,
    /// Something about what was asked that the delivery has to say.
    pub note: Option<JsString>,
}

/// A build of the simulator export under `evidence_run_id`; the call is made at once.
pub type SimulatorBuild = Rc<dyn Fn(String) -> Task<Result<PlayerBuildEvidence, AppError>>>;

/// A simulator export of the project's iOS build, or why none can be asked for.
#[derive(Clone)]
pub enum SimulatorExport {
    Unavailable(JsString),
    Build(SimulatorBuild),
}

pub trait DeviceInstaller {
    /// The owner named a physical device: only then may its receipt be admitted.
    fn names_a_device(&self) -> bool;
    /// The call is made at once.
    fn install(
        &self,
        project_root: &str,
        artifact_path: &JsString,
        platform: MobilePlatform,
        evidence_run_id: &str,
    ) -> Task<Result<InstallAnswer, AppError>>;
    /// `simulatorExport?(projectRoot)`: `None` where the installer has none.
    fn simulator_export(&self, _project_root: &str) -> Option<SimulatorExport> {
        None
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MobileArtifact {
    pub platform: MobilePlatform,
    pub artifact_path: JsString,
    /// The builder stated this is already a Simulator-SDK export.
    pub simulator_sdk: bool,
    pub chosen_platform: bool,
}

fn platform_of(target: BuildTarget) -> Option<MobilePlatform> {
    match target {
        BuildTarget::Android => Some(PhonePlatform::Android),
        BuildTarget::Ios => Some(PhonePlatform::Ios),
        _ => None,
    }
}

fn build_target(text: Option<&JsString>) -> Result<Option<BuildTarget>, JsError> {
    let text = text.map(JsString::to_string_lossy);
    target_of_build(text.as_deref())
}

/// The mobile artifacts a handheld design's proven build left, one per platform.
pub fn device_artifacts_of(
    gdd_text: Option<&JsString>,
    build: Option<&PlayerBuildEvidence>,
) -> Result<Vec<MobileArtifact>, JsError> {
    if !asks_for_mobile(gdd_text.cloned())? {
        return Ok(Vec::new());
    }
    let Some(build) = build else {
        return Ok(Vec::new());
    };
    // Each listed artifact was proven on its own, whatever the first platform's build did.
    let built: Vec<(Option<&JsString>, &JsString, Option<&JsString>)> =
        match build.artifacts.as_ref().filter(|a| !a.is_empty()) {
            Some(artifacts) => artifacts
                .iter()
                .map(|a| (a.target.as_ref(), &a.artifact_path, a.ios_sdk.as_ref()))
                .collect(),
            None => match build.artifact_path.as_ref() {
                Some(path) if build.ran && build.ok == Some(true) && !path.is_empty() => {
                    vec![(build.target.as_ref(), path, build.ios_sdk.as_ref())]
                }
                _ => Vec::new(),
            },
        };
    let mut artifacts: Vec<MobileArtifact> = Vec::new();
    for (target, artifact_path, ios_sdk) in built {
        let named = match build_target(target)? {
            Some(found) => Some(found),
            None => build_target(Some(artifact_path))?,
        };
        let Some(platform) = named.and_then(platform_of) else {
            continue;
        };
        if artifacts.iter().any(|a| a.platform == platform) {
            continue;
        }
        let chosen = build
            .phone_build
            .as_ref()
            .is_some_and(|p| p.outcome == PhoneBuildOutcome::Built && p.platform == platform);
        artifacts.push(MobileArtifact {
            platform,
            artifact_path: artifact_path.clone(),
            simulator_sdk: ios_sdk.is_some_and(|s| *s == "simulator"),
            chosen_platform: chosen,
        });
    }
    Ok(artifacts)
}

/// The ticket one install is dispatched under; `kind` is `player-install`.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallBinding {
    pub kind: EvidenceKind,
    pub medium: Vec<EvidenceMedium>,
    pub target: MobilePlatform,
    pub artifact_path: JsString,
    pub process_owned: bool,
    pub artifact_built_in_place: bool,
}

/// What a ticket is asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum TicketRequest {
    Install(InstallBinding),
    /// `{ kind: "player-build", medium: "builder", target: "ios" }`.
    SimulatorBuild,
}

pub fn install_binding(
    installer: &dyn DeviceInstaller,
    platform: MobilePlatform,
    artifact_path: &JsString,
) -> Result<InstallBinding, JsError> {
    let medium = if installer.names_a_device() {
        vec![
            EvidenceMedium::Emulator,
            EvidenceMedium::Simulator,
            EvidenceMedium::Device,
        ]
    } else {
        vec![EvidenceMedium::Emulator, EvidenceMedium::Simulator]
    };
    // An Xcode project is built by the run that installs it, so its folder may not be
    // byte-identical afterwards.
    let artifact_built_in_place = platform == PhonePlatform::Ios
        && !re!(r"\.(?:app|ipa)\/?$", "i").test_u(artifact_path.units())?
        && Path::new(&artifact_path.to_string_lossy()).is_dir();
    Ok(InstallBinding {
        kind: EvidenceKind::PlayerInstall,
        medium,
        target: platform,
        artifact_path: artifact_path.clone(),
        process_owned: false,
        artifact_built_in_place,
    })
}

/// What a ticketed run brought back.
#[derive(Clone, Debug, PartialEq)]
pub enum TicketValue {
    Install(InstallAnswer),
    Build(Box<PlayerBuildEvidence>),
}

/// `{ value, receipt? }`, what the run gives the coordinator.
#[derive(Clone, Debug, PartialEq)]
pub struct Receipted {
    pub value: TicketValue,
    pub receipt: Option<JsString>,
}

pub fn with_receipt(value: TicketValue) -> Receipted {
    let receipt = match &value {
        TicketValue::Install(answer) => answer.receipt.clone(),
        TicketValue::Build(build) => build.receipt.clone(),
    };
    Receipted { value, receipt }
}

/// The work of one ticket, given its run id; the call is made at once.
pub type TicketRun = Rc<dyn Fn(String) -> Task<Result<Receipted, AppError>>>;
pub type OnDecision = Rc<dyn Fn(EvidenceDecision)>;
/// The coordinator: issues a ticket, runs the work under it and judges its receipt.
pub type Ticketed =
    Rc<dyn Fn(TicketRequest, TicketRun, OnDecision) -> Task<Result<TicketValue, AppError>>>;

#[derive(Clone)]
pub struct DeviceStage {
    pub project_root: String,
    pub installer: Rc<dyn DeviceInstaller>,
    pub artifacts: Vec<MobileArtifact>,
    pub ticketed: Ticketed,
}

/// The stage: each artifact installed under its own ticket, one after the other.
pub async fn run_device_stage(params: DeviceStage) -> Result<Vec<DeviceRunEvidence>, JsError> {
    let mut runs = Vec::new();
    for artifact in &params.artifacts {
        let installed = start(install_one(
            params.clone(),
            artifact.platform,
            artifact.artifact_path.clone(),
        ))
        .await?;
        let mut run = installed;
        if artifact.simulator_sdk {
            run.simulator_sdk = Some(true);
        }
        if artifact.chosen_platform {
            run.chosen_platform = Some(true);
        }
        let refused_by_simulator = artifact.platform == PhonePlatform::Ios
            && !artifact.simulator_sdk
            && run.status == DeviceRunStatus::NotTried
            && run.target_kind.as_ref().is_some_and(|k| *k == "simulator");
        runs.push(if refused_by_simulator {
            start(on_simulator_export(params.clone(), run)).await?
        } else {
            run
        });
    }
    Ok(runs)
}

/// `prefix` + `text`.
fn after(prefix: &str, text: &JsString) -> JsString {
    let mut out = JsString::from(prefix);
    out.push(text);
    out
}

fn why(message: &str) -> Result<JsString, JsError> {
    one_line(&JsString::from(message), None)
}

/// A run that reads nothing but that it was not tried.
fn not_run(
    platform: MobilePlatform,
    artifact_path: JsString,
    status: DeviceRunStatus,
    detail: JsString,
) -> DeviceRunEvidence {
    DeviceRunEvidence {
        platform,
        artifact_path,
        status,
        detail,
        target: None,
        target_kind: None,
        on_simulator_export: None,
        chosen_platform: None,
        simulator_sdk: None,
        watched_seconds: None,
        screenshot: None,
        lines: None,
        note: None,
    }
}

/// The ticket's work was answered with the other kind of value.
const WRONG_ANSWER: &str = "the ticket answered with another run's value";

async fn install_one(
    params: DeviceStage,
    platform: MobilePlatform,
    artifact_path: JsString,
) -> Result<DeviceRunEvidence, JsError> {
    let decision: Rc<RefCell<Option<EvidenceDecision>>> = Rc::default();
    let attempt: Result<DeviceRunEvidence, String> = async {
        let binding = install_binding(params.installer.as_ref(), platform, &artifact_path)
            .map_err(|e| e.message)?;
        let run: TicketRun = {
            let installer = params.installer.clone();
            let project_root = params.project_root.clone();
            let artifact_path = artifact_path.clone();
            Rc::new(move |run_id: String| {
                let installer = installer.clone();
                let project_root = project_root.clone();
                let artifact_path = artifact_path.clone();
                start(async move {
                    let answer = installer
                        .install(&project_root, &artifact_path, platform, &run_id)
                        .await?;
                    Ok::<_, AppError>(with_receipt(TicketValue::Install(answer)))
                })
            })
        };
        let on_decision: OnDecision = {
            let decision = decision.clone();
            Rc::new(move |d| *decision.borrow_mut() = Some(d))
        };
        let value = (params.ticketed)(TicketRequest::Install(binding), run, on_decision)
            .await
            .map_err(|e| e.message)?;
        let TicketValue::Install(answer) = value else {
            return Err(WRONG_ANSWER.to_owned());
        };
        read_install(
            &params.project_root,
            platform,
            &artifact_path,
            &answer,
            decision.borrow().as_ref(),
        )
        .map_err(|e| e.message)
    }
    .await;
    match attempt {
        Ok(run) => Ok(run),
        Err(message) => Ok(not_run(
            platform,
            artifact_path,
            DeviceRunStatus::NotTried,
            after("the install could not be carried out: ", &why(&message)?),
        )),
    }
}

/// The simulator was there and the delivered export did not get onto it: build one for the
/// simulator and try that. When none can be made, the first run stands and says why.
async fn on_simulator_export(
    params: DeviceStage,
    delivered: DeviceRunEvidence,
) -> Result<DeviceRunEvidence, JsError> {
    let without = |reason: JsString| {
        let mut run = delivered.clone();
        run.note = Some(noted(delivered.note.as_ref(), &reason));
        run
    };
    let Some(source) = params.installer.simulator_export(&params.project_root) else {
        return Ok(delivered);
    };
    let build = match source {
        SimulatorExport::Unavailable(reason) => return Ok(without(reason)),
        SimulatorExport::Build(build) => build,
    };
    let decision: Rc<RefCell<Option<EvidenceDecision>>> = Rc::default();
    let run: TicketRun = Rc::new(move |run_id: String| {
        let build = build.clone();
        start(async move {
            let built = build(run_id).await?;
            Ok::<_, AppError>(with_receipt(TicketValue::Build(Box::new(built))))
        })
    });
    let on_decision: OnDecision = {
        let decision = decision.clone();
        Rc::new(move |d| *decision.borrow_mut() = Some(d))
    };
    let answered = (params.ticketed)(TicketRequest::SimulatorBuild, run, on_decision).await;
    let built = match answered {
        Ok(TicketValue::Build(built)) => *built,
        Ok(TicketValue::Install(_)) => {
            return Ok(without(after(
                "a simulator export could not be made: ",
                &why(WRONG_ANSWER)?,
            )));
        }
        Err(err) => {
            return Ok(without(after(
                "a simulator export could not be made: ",
                &why(&err.message)?,
            )));
        }
    };
    // A build with no receipt is refused too.
    let refused = match decision.borrow().as_ref() {
        Some(EvidenceDecision::Refused { refusal, detail }) => {
            let mut said = after("its build receipt was refused (", &refusal.as_str().into());
            said.push_str(": ");
            said.push(detail);
            said.push_str(")");
            Some(said)
        }
        _ => None,
    };
    let artifact_path = built.artifact_path.clone().filter(|p| !p.is_empty());
    let built_path = match artifact_path {
        Some(path) if refused.is_none() && built.ok == Some(true) => path,
        _ => {
            let said = refused.unwrap_or_else(|| {
                let reasons = built.reasons.as_ref().map(|r| joined(r, "; "));
                reasons
                    .filter(|r| !r.is_empty())
                    .or_else(|| built.detail.clone().filter(|d| !d.is_empty()))
                    .unwrap_or_else(|| "it named no artifact".into())
            });
            return Ok(without(after(
                "a simulator export was asked of unity_build_player and not made: ",
                &one_line(&said, Some(600))?,
            )));
        }
    };
    let again = start(install_one(
        params.clone(),
        PhonePlatform::Ios,
        built_path.clone(),
    ))
    .await?;
    let mut which = after(
        "this was a simulator export built for this trial (",
        &built_path,
    );
    which.push_str("), not the delivered build (");
    which.push(&delivered.artifact_path);
    which.push_str(")");
    let note = noted(again.note.as_ref(), &which);
    Ok(DeviceRunEvidence {
        on_simulator_export: Some(true),
        note: Some(note),
        ..again
    })
}

fn noted(before: Option<&JsString>, more: &JsString) -> JsString {
    match before {
        None => more.clone(),
        Some(before) => {
            let mut out = before.clone();
            out.push_str("; ");
            out.push(more);
            out
        }
    }
}

fn joined(parts: &[JsString], with: &str) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(with);
        }
        out.push(part);
    }
    out
}

/// The producer's own JSON verdict, out of the tool's answer.
fn parse_verdict(content: &JsString) -> Result<Option<Object>, JsError> {
    let blocks = re!(r"```json\s*\n([\s\S]*?)\n```", "g").all_u(content.units())?;
    for block in blocks {
        let Some((from, to)) = block.captures.get(1).copied().flatten() else {
            continue;
        };
        let text = JsString::from_units(content.units().get(from..to).unwrap_or_default().to_vec());
        let Ok(value) = sb_js::json::parse_js(&text) else {
            continue;
        };
        let Some(parsed) = value.as_object() else {
            continue;
        };
        if ["installed", "launched"]
            .iter()
            .all(|k| parsed.get(*k).and_then(Value::as_bool).is_some())
        {
            return Ok(Some(parsed.clone()));
        }
    }
    Ok(None)
}

/// Device log text goes into a report and a worker's prompt: one capped line each. `max` is 300
/// where the original leaves it out.
pub fn one_line(text: &JsString, max: Option<usize>) -> Result<JsString, JsError> {
    let flat = re!(r"[\u0000-\u001f\u007f]+", "g").replace_u(text.units(), " ")?;
    let clean = sanitize_secrets(JsString::from_units(trim_units(&flat).to_vec()))?;
    Ok(clip(&clean, max.unwrap_or(300)))
}

/// `.slice(0, max)`.
fn clip(text: &JsString, max: usize) -> JsString {
    let kept = text.units().len().min(max);
    JsString::from_units(text.units().get(..kept).unwrap_or_default().to_vec())
}

fn strings(value: Option<&Value>) -> Vec<JsString> {
    value
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| !trim_units(s.units()).is_empty())
        .cloned()
        .collect()
}

/// `String(value)`.
fn text_of(value: Option<&Value>) -> Result<JsString, JsError> {
    Ok(match value {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => sb_js::template_string(other, &mut DepthGuard::new(1000))?.into(),
    })
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

pub fn read_install(
    project_root: &str,
    platform: MobilePlatform,
    artifact_path: &JsString,
    answer: &InstallAnswer,
    decision: Option<&EvidenceDecision>,
) -> Result<DeviceRunEvidence, JsError> {
    let base = |status, detail| DeviceRunEvidence {
        note: answer.note.clone(),
        ..not_run(platform, artifact_path.clone(), status, detail)
    };
    let verdict = if answer.unavailable == Some(true) {
        None
    } else {
        parse_verdict(&answer.content)?
    };
    let Some(verdict) = verdict else {
        let said = re!(r"^Error:\s*", "").replace_u(answer.content.units(), "")?;
        let said = one_line(&JsString::from_units(said), Some(600))?;
        let detail = if said.is_empty() {
            "unity_install_player answered nothing".into()
        } else {
            said
        };
        return Ok(base(DeviceRunStatus::NotTried, detail));
    };
    let device = verdict.get("target").filter(|t| truthy(t));
    let mut target = None;
    let mut target_kind = None;
    if let Some(device) = device {
        let field = |key: &str| device.as_object().and_then(|o| o.get(key));
        let kind = text_of(field("kind"))?;
        let mut label = kind.clone();
        label.push_str(" ");
        label.push(&text_of(field("name"))?);
        label.push_str(" (");
        label.push(&text_of(field("id"))?);
        label.push_str(")");
        target = Some(one_line(&label, Some(160))?);
        target_kind = Some(text_of(field("kind"))?);
    }
    let screenshot = screenshot_in(project_root, verdict.get("screenshotPath"));
    let watched_seconds = verdict.get("watchSeconds").and_then(Value::as_number);
    let seen = |status, detail| DeviceRunEvidence {
        target: target.clone(),
        target_kind: target_kind.clone(),
        screenshot: screenshot.clone(),
        watched_seconds,
        ..base(status, detail)
    };
    let reasons = one_line(&joined(&strings(verdict.get("reasons")), "; "), Some(600))?;
    let is =
        |key: &str, expected: bool| verdict.get(key).and_then(Value::as_bool) == Some(expected);
    if !is("installed", true) || !is("launched", true) {
        let detail = if reasons.is_empty() {
            "the app was not launched".into()
        } else {
            reasons
        };
        return Ok(DeviceRunEvidence {
            target,
            target_kind,
            ..base(DeviceRunStatus::NotTried, detail)
        });
    }
    let crash = strings(verdict.get("crashLines"));
    let exception = strings(verdict.get("exceptionLines"));
    // What the admitted record itself says: a pass is read from it, not from the text beside it.
    let stamped = match decision {
        Some(EvidenceDecision::Admitted { record, .. }) => record.payload.as_ref(),
        _ => None,
    };
    // A failure needs no receipt to be believed; only a pass does. The one exception is a
    // record about other bytes than the ones built.
    let other_bytes = matches!(
        decision,
        Some(EvidenceDecision::Refused {
            refusal: EvidenceRefusal::ArtifactMismatch,
            ..
        })
    );
    let stopped = is("stillRunning", false);
    if !other_bytes && (stopped || !crash.is_empty() || !exception.is_empty()) {
        let mut what: Vec<JsString> = Vec::new();
        if stopped {
            what.push("the app was no longer running when the watch ended".into());
        }
        if !crash.is_empty() {
            what.push(format!("{} crash line(s) in its log", crash.len()).into());
        }
        if !exception.is_empty() {
            what.push(format!("{} exception line(s) in its log", exception.len()).into());
        }
        let mut lines = Vec::new();
        for line in crash.iter().chain(&exception).take(10) {
            lines.push(one_line(line, None)?);
        }
        return Ok(DeviceRunEvidence {
            lines: Some(lines),
            ..seen(DeviceRunStatus::Defect, joined(&what, ", "))
        });
    }
    let admitted = matches!(decision, Some(EvidenceDecision::Admitted { .. }));
    if !admitted {
        let refused = match decision {
            Some(EvidenceDecision::Refused { refusal, detail }) => {
                let mut why = JsString::from(refusal.as_str());
                why.push_str(": ");
                why.push(detail);
                why
            }
            _ => "no receipt was judged".into(),
        };
        let mut detail = after("its receipt was not admitted (", &refused);
        detail.push_str(")");
        if !reasons.is_empty() {
            detail.push_str("; ");
            detail.push(&reasons);
        }
        return Ok(seen(
            DeviceRunStatus::Unverified,
            one_line(&detail, Some(600))?,
        ));
    }
    let stamp = |key: &str| stamped.and_then(|p| p.get(key)).and_then(Value::as_bool) == Some(true);
    if !is("ok", true) || !stamp("ok") || !stamp("stillRunning") {
        let detail = if reasons.is_empty() {
            "the producer did not call the run ok".into()
        } else {
            reasons
        };
        return Ok(seen(DeviceRunStatus::Unverified, detail));
    }
    Ok(seen(
        DeviceRunStatus::Ran,
        "it was still running, with no crash or exception line".into(),
    ))
}

/// The screenshot's project-relative path, when it is a file inside the project.
fn screenshot_in(project_root: &str, path: Option<&Value>) -> Option<JsString> {
    let path = path?.as_str()?.to_string_lossy();
    if !Path::new(&path).exists() {
        return None;
    }
    let root = sb_log::node_fs::canonicalize(project_root).ok()?;
    let real = sb_log::node_fs::canonicalize(&path).ok()?;
    let (root, real) = (root.to_string_lossy(), real.to_string_lossy());
    is_at_or_inside(&root, &real, &NATIVE)
        .then(|| NATIVE.relative(&root, &real).replace('\\', "/").into())
}

/// The step or command that would try this build, when the campaign could not.
fn how_to_try(run: &DeviceRunEvidence) -> Result<JsString, JsError> {
    let path = &run.artifact_path;
    let quoted = |before: &str, after_path: &str| {
        let mut out = after(before, path);
        out.push_str(after_path);
        out
    };
    if run.platform == PhonePlatform::Android {
        let install = if re!(r"\.apk$", "i").test_u(path.units())? {
            quoted("`adb install -r \"", "\"`")
        } else {
            quoted("unity_install_player with artifactPath \"", "\"")
        };
        let mut out = after(
            "start an Android emulator (`emulator -list-avds`, then `emulator -avd <name>`) or unlock a connected phone, then run ",
            &install,
        );
        out.push_str(" and open the app; to have the campaign use a phone, set CAMPAIGN_DEVICE_ID to its `adb devices` serial.");
        return Ok(out);
    }
    if run.chosen_platform == Some(true) && run.simulator_sdk == Some(true) {
        let mut out = quoted(
            "open \"",
            "/Unity-iPhone.xcodeproj\" in Xcode, choose a simulator and press Run, ",
        );
        out.push(&quoted(
            "or boot one and run unity_install_player with artifactPath \"",
            "\".",
        ));
        return Ok(out);
    }
    let mut open = if re!(r"\.app\/?$", "i").test_u(path.units())? {
        quoted("`xcrun simctl install booted \"", "\"`")
    } else {
        quoted(
            "open \"",
            "/Unity-iPhone.xcodeproj\" in Xcode and press Run",
        )
    };
    open.push_str(
        "; a Device-SDK export runs on a phone only (set CAMPAIGN_DEVICE_ID to its id from `xcrun devicectl list devices`). \
For a simulator, build with unity_build_player target \"ios\" iosSdk \"simulator\" and run unity_install_player on it \
(a Strada.MCP or Strada.Core without that option needs Player Settings > iOS > Target SDK set to Simulator SDK and a new build).",
    );
    Ok(open)
}

/// The delivery report's lines. A handheld design with nothing to install says so.
pub fn device_report_lines(
    gdd_text: Option<&JsString>,
    runs: Option<&[DeviceRunEvidence]>,
) -> Result<Vec<JsString>, JsError> {
    if !asks_for_mobile(gdd_text.cloned())? {
        return Ok(Vec::new());
    }
    let Some(runs) = runs else {
        return Ok(vec![
            "NOT TRIED ON A DEVICE: the device stage did not run for this build.".into(),
        ]);
    };
    if runs.is_empty() {
        return Ok(vec![
            "NOT TRIED ON A DEVICE: there was no proven Android or iOS build to install.".into(),
        ]);
    }
    let mut lines = Vec::new();
    for run in runs {
        let platform = run.platform.as_str();
        let around = |before: &str, value: Option<&JsString>, after_value: &str| match value {
            None => JsString::new(),
            Some(value) => {
                let mut out = after(before, value);
                out.push_str(after_value);
                out
            }
        };
        let note = around(" Note: ", run.note.as_ref(), ".");
        let shot = around(" Screenshot: ", run.screenshot.as_ref(), "");
        let on = around(" on ", run.target.as_ref(), "");
        let watched = run.watched_seconds.map_or_else(JsString::new, |s| {
            format!(" for {} s", number_to_string(s)).into()
        });
        let mut parts: Vec<JsString> = Vec::new();
        match run.status {
            DeviceRunStatus::Ran => parts.extend([
                format!("ON A DEVICE ({platform}): installed and ran").into(),
                on,
                watched,
                "; ".into(),
                run.detail.clone(),
                ".".into(),
                shot,
                note,
            ]),
            DeviceRunStatus::Defect => parts.extend([
                format!("ON A DEVICE ({platform}): FAILED").into(),
                on,
                watched,
                ": ".into(),
                run.detail.clone(),
                ".".into(),
                shot,
                note,
            ]),
            DeviceRunStatus::Unverified => parts.extend([
                format!("ON A DEVICE ({platform}): launched").into(),
                on,
                watched,
                " but NOT VERIFIED: ".into(),
                run.detail.clone(),
                ".".into(),
                shot,
                note,
                " To try it: ".into(),
                how_to_try(run)?,
            ]),
            DeviceRunStatus::NotTried => parts.extend([
                format!("NOT TRIED ON A DEVICE ({platform}): ").into(),
                run.detail.clone(),
                note,
                " To try it: ".into(),
                how_to_try(run)?,
            ]),
        }
        lines.push(joined(&parts, ""));
    }
    Ok(lines)
}

fn defects(runs: Option<&[DeviceRunEvidence]>) -> impl Iterator<Item = &DeviceRunEvidence> {
    runs.unwrap_or_default()
        .iter()
        .filter(|r| r.status == DeviceRunStatus::Defect)
}

/// One sentence per defect, for the missing proofs. No log text: these are read by word.
pub fn device_proofs(runs: Option<&[DeviceRunEvidence]>) -> Vec<JsString> {
    defects(runs)
        .map(|r| {
            let mut out = JsString::from(
                format!(
                    "the game failed on the {} target it was installed on: ",
                    r.platform.as_str()
                )
                .as_str(),
            );
            out.push(&r.detail);
            clip(&out, 220)
        })
        .collect()
}

/// What the next attempt is told: the lines the device logged are its evidence.
pub fn device_defect_clause(runs: Option<&[DeviceRunEvidence]>) -> JsString {
    let mut out = JsString::new();
    for r in defects(runs) {
        out.push_str("\nDEVICE RUN FAILED: the campaign installed the ");
        out.push_str(r.platform.as_str());
        out.push_str(" build on ");
        match &r.target {
            Some(target) => out.push(target),
            None => out.push_str("a device"),
        }
        out.push_str(" (unity_install_player) and ");
        out.push(&r.detail);
        out.push_str(".");
        match r.lines.as_ref().filter(|l| !l.is_empty()) {
            Some(lines) => {
                let indented: Vec<JsString> = lines.iter().map(|l| after("  ", l)).collect();
                out.push_str(" Its log:\n");
                out.push(&joined(&indented, "\n"));
                out.push_str("\n");
            }
            None => out.push_str(" "),
        }
        out.push_str("Fix what it shows and build again with unity_build_player");
        out.push_str(&rebuild_arguments(r));
        out.push_str("; unity_install_player runs that build the same way, and the delivery installs it again itself.");
    }
    out
}

/// What unity_build_player is asked so that it rebuilds what ran.
fn rebuild_arguments(run: &DeviceRunEvidence) -> String {
    let chosen = run.chosen_platform == Some(true);
    if run.on_simulator_export == Some(true) || (chosen && run.simulator_sdk == Some(true)) {
        " (target \"ios\", iosSdk \"simulator\")".to_owned()
    } else if chosen {
        format!(" (target \"{}\")", run.platform.as_str())
    } else {
        String::new()
    }
}

/// Is this unrunnable-here build the one the device stage answers for?
pub fn device_stage_answers(
    runs: Option<&[DeviceRunEvidence]>,
    target_or_artifact: Option<&str>,
) -> Result<bool, JsError> {
    let platform = target_of_build(target_or_artifact)?.and_then(platform_of);
    Ok(platform.is_some_and(|platform| {
        runs.unwrap_or_default()
            .iter()
            .any(|r| r.platform == platform)
    }))
}
