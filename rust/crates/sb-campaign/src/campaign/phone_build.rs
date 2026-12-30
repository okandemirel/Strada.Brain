//! `campaign/phone-build.ts`: the phone build of a design that asks for a phone or tablet and
//! names no system.
//!
//! The project's own build stays as it is; beside it one phone platform that can be tried on
//! this machine is built and handed to the device stage among the build's artifacts. Only what
//! the producer says is read.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use sb_acceptance::campaign::device_run::{
    DeviceInstaller, MobilePlatform, OnDecision, Receipted, SimulatorExport, TicketRun,
    TicketValue, one_line, with_receipt,
};
use sb_acceptance::campaign::gdd_platform::{
    BuildTarget, asks_for_mobile, build_satisfies_target, gdd_platform, refused_targets,
    target_of_build,
};
use sb_acceptance::campaign::producer_evidence::EvidenceDecision;
use sb_acceptance::campaign::types::{
    BuildArtifact, CampaignMilestone, PhoneBuildOutcome, PhoneBuildRecord, PlayerBuildEvidence,
};
use sb_contracts::AppError;
use sb_js::{JsError, JsString};
use sb_rt::{Task, start};

use crate::Error;

/// `result.exitCode` of Strada.Core's player builder when the Editor has no build support for
/// the target.
const NO_BUILD_SUPPORT_EXIT: f64 = 23.0;

#[derive(Clone, Debug, PartialEq)]
pub struct TicketedBuild {
    /// What the campaign may credit: a pass whose receipt is refused is a build that did not run.
    pub built: PlayerBuildEvidence,
    /// What the producer answered, whatever was made of its receipt.
    pub said: PlayerBuildEvidence,
}

/// One build of one run id; the call is made at once.
pub type BuildRun = Rc<dyn Fn(String) -> Task<Result<PlayerBuildEvidence, AppError>>>;

/// `build(target, runId)`.
pub type PlatformBuild =
    Rc<dyn Fn(MobilePlatform, String) -> Task<Result<PlayerBuildEvidence, AppError>>>;

/// `ticketed(target, make)`.
pub type TicketedPlatformBuild =
    Rc<dyn Fn(MobilePlatform, BuildRun) -> Task<Result<TicketedBuild, AppError>>>;

fn not_run(detail: JsString) -> PlayerBuildEvidence {
    PlayerBuildEvidence {
        ran: false,
        detail: Some(detail),
        ..PlayerBuildEvidence::default()
    }
}

/// One player build under its ticket. `dispatch` issues it; `refusal_of` reads the receiver's
/// decision.
pub async fn ticketed_build(
    dispatch: impl FnOnce(TicketRun, OnDecision) -> Task<Result<PlayerBuildEvidence, AppError>>,
    refusal_of: impl FnOnce(Option<&EvidenceDecision>) -> Option<JsString>,
    make: BuildRun,
) -> TicketedBuild {
    let decision: Rc<RefCell<Option<EvidenceDecision>>> = Rc::default();
    let run: TicketRun = Rc::new(move |run_id: String| {
        let make = make.clone();
        start(async move {
            let built = make(run_id).await?;
            Ok::<Receipted, AppError>(with_receipt(TicketValue::Build(Box::new(built))))
        })
    });
    let on_decision: OnDecision = {
        let decision = decision.clone();
        Rc::new(move |d| *decision.borrow_mut() = Some(d))
    };
    let said = dispatch(run, on_decision).await.unwrap_or_else(|err| {
        not_run(JsString::from(
            format!("the player build could not run ({})", err.message).as_str(),
        ))
    });
    let refused = refusal_of(decision.borrow().as_ref());
    // Only a pass needs a receipt. The receiver refuses a non-zero exit, which is how every
    // failed build ends: its errors are the worker's, not "did not run".
    let failed = said.ran && said.ok != Some(true);
    let built = match refused {
        Some(refused) if !failed => not_run(refused),
        _ => said.clone(),
    };
    TicketedBuild { said, built }
}

/// The phone platforms to try, the one this machine can run first; one the document refuses is
/// left out. `host` is Node's `process.platform`.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn phone_candidates(
    gdd_text: Option<&JsString>,
    host: &str,
) -> Result<Vec<MobilePlatform>, JsError> {
    let order = if host == "darwin" {
        [MobilePlatform::Ios, MobilePlatform::Android]
    } else {
        [MobilePlatform::Android, MobilePlatform::Ios]
    };
    let refused = refused_targets(gdd_text.cloned())?;
    let left: Vec<MobilePlatform> = order
        .into_iter()
        .filter(|platform| !refused.iter().any(|r| r.as_str() == platform.as_str()))
        .collect();
    Ok(if left.is_empty() {
        order.to_vec()
    } else {
        left
    })
}

/// The project's own target, once a phone build has been made beside it. The builder leaves the
/// Editor on what it last built, so asking for no target would from then on build the phone.
/// `None` until then.
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn kept_project_target(
    milestones: Option<&[CampaignMilestone]>,
) -> Result<Option<BuildTarget>, JsError> {
    let kept = milestones
        .unwrap_or_default()
        .iter()
        .rev()
        .find_map(|m| m.evidence.project_build_target.as_ref());
    target_of(kept)
}

fn target_of(text: Option<&JsString>) -> Result<Option<BuildTarget>, JsError> {
    target_of_build(text.map(JsString::to_string_lossy).as_deref())
}

pub struct PhoneBuildContext {
    pub gdd_text: Option<JsString>,
    pub project_root: String,
    /// Without one nothing can try a phone build, and none is made.
    pub installer: Option<Rc<dyn DeviceInstaller>>,
    pub build: PlatformBuild,
    pub ticketed: TicketedPlatformBuild,
    /// Node's `process.platform` ([`process_platform`]); it orders the phone platforms.
    pub host: &'static str,
}

/// `process.platform` of this machine.
#[must_use]
pub fn process_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

#[derive(Clone)]
enum Attempt {
    Built {
        artifact_path: JsString,
        ios_sdk: Option<JsString>,
    },
    Not {
        outcome: Failure,
        why: JsString,
        simulator_sdk: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure {
    NoModule,
    NotBuilt,
    Failed,
}

/// The future `with_phone_build` answers with.
pub type PhoneBuilt = Pin<Box<dyn Future<Output = Result<PlayerBuildEvidence, Error>>>>;

/// The project's build with the phone build beside it, when the design needs one. `milestone`
/// is where the project's own target is kept; what is written to it is written before the
/// future is first polled.
pub fn with_phone_build(
    project: PlayerBuildEvidence,
    milestone: Option<&mut CampaignMilestone>,
    context: PhoneBuildContext,
) -> PhoneBuilt {
    match decide(project, milestone, &context) {
        Ok(Decided::Done(build)) => Box::pin(std::future::ready(Ok(*build))),
        Ok(Decided::Try(project, installer)) => Box::pin(make_beside(*project, context, installer)),
        Err(err) => Box::pin(std::future::ready(Err(err.into()))),
    }
}

enum Decided {
    Done(Box<PlayerBuildEvidence>),
    Try(Box<PlayerBuildEvidence>, Rc<dyn DeviceInstaller>),
}

/// Everything up to the first build, which awaits nothing.
fn decide(
    mut project: PlayerBuildEvidence,
    milestone: Option<&mut CampaignMilestone>,
    context: &PhoneBuildContext,
) -> Result<Decided, JsError> {
    let done = |build| Ok(Decided::Done(Box::new(build)));
    // A project build that did not prove goes back to work as it is.
    let Some(installer) = context.installer.clone() else {
        return done(project);
    };
    if !project.ran || project.ok != Some(true) {
        return done(project);
    }
    let gdd = context.gdd_text.clone();
    if !gdd_platform(gdd.clone())?.targets.is_empty() || !asks_for_mobile(gdd)? {
        return done(project);
    }
    let own = match target_of(project.target.as_ref())? {
        Some(own) => Some(own),
        None => target_of(project.artifact_path.as_ref())?,
    };
    let own = match own {
        Some(BuildTarget::Android) => Some(MobilePlatform::Android),
        Some(BuildTarget::Ios) => Some(MobilePlatform::Ios),
        _ => None,
    };
    if let Some(platform) = own {
        project.phone_build = Some(PhoneBuildRecord {
            platform,
            outcome: PhoneBuildOutcome::Project,
            missing: None,
            why: None,
            simulator_sdk: None,
        });
        return done(project);
    }
    if let (Some(milestone), Some(target)) = (milestone, &project.target) {
        milestone.evidence.project_build_target = Some(target.clone());
    }
    Ok(Decided::Try(Box::new(project), installer))
}

async fn make_beside(
    mut project: PlayerBuildEvidence,
    context: PhoneBuildContext,
    installer: Rc<dyn DeviceInstaller>,
) -> Result<PlayerBuildEvidence, Error> {
    let mut missing: Vec<JsString> = Vec::new();
    let candidates = phone_candidates(context.gdd_text.as_ref(), context.host)?;
    let record = |platform, outcome, why, simulator_sdk, missing: &[JsString]| PhoneBuildRecord {
        platform,
        outcome,
        missing: (!missing.is_empty()).then(|| missing.to_vec()),
        why,
        simulator_sdk,
    };
    let context = Rc::new(context);
    for platform in &candidates {
        let platform = *platform;
        let tried = {
            let (context, installer, project) =
                (context.clone(), installer.clone(), project.clone());
            start(async move { attempt(platform, &context, installer.as_ref(), &project).await })
                .await?
        };
        match tried {
            Attempt::Not {
                outcome: Failure::NoModule,
                why,
                ..
            } => {
                let mut line = JsString::from(format!("{}: ", platform.as_str()).as_str());
                line.push(&why);
                missing.push(line);
            }
            Attempt::Not {
                outcome,
                why,
                simulator_sdk,
            } => {
                let outcome = if outcome == Failure::NotBuilt {
                    PhoneBuildOutcome::NotBuilt
                } else {
                    PhoneBuildOutcome::Failed
                };
                project.phone_build = Some(record(
                    platform,
                    outcome,
                    Some(why),
                    simulator_sdk.then_some(true),
                    &missing,
                ));
                return Ok(project);
            }
            Attempt::Built {
                artifact_path,
                ios_sdk,
            } => {
                let simulator = ios_sdk
                    .as_ref()
                    .is_some_and(|s| s.units() == units("simulator"));
                let ios_sdk = ios_sdk.filter(|s| !s.is_empty());
                project
                    .artifacts
                    .get_or_insert_default()
                    .push(BuildArtifact {
                        target: Some(JsString::from(platform.as_str())),
                        artifact_path,
                        ios_sdk,
                    });
                project.phone_build = Some(record(
                    platform,
                    PhoneBuildOutcome::Built,
                    None,
                    simulator.then_some(true),
                    &missing,
                ));
                return Ok(project);
            }
        }
    }
    // `candidates` is never empty.
    if let Some(last) = candidates.last() {
        project.phone_build = Some(record(
            *last,
            PhoneBuildOutcome::NotBuilt,
            None,
            None,
            &missing,
        ));
    }
    Ok(project)
}

async fn attempt(
    platform: MobilePlatform,
    context: &PhoneBuildContext,
    installer: &dyn DeviceInstaller,
    project: &PlayerBuildEvidence,
) -> Result<Attempt, Error> {
    let ordinary = || {
        let build = context.build.clone();
        (context.ticketed)(platform, Rc::new(move |run_id| build(platform, run_id)))
    };
    // With no device named, the campaign installs on a simulator, which refuses a Device-SDK
    // export: the simulator's is asked for at once, not after one.
    let simulator = if platform == MobilePlatform::Ios && !installer.names_a_device() {
        installer.simulator_export(&context.project_root)
    } else {
        None
    };
    let Some(SimulatorExport::Build(simulator)) = simulator else {
        let answered = ordinary().await?;
        return judge(platform, answered, project);
    };
    let asked = (context.ticketed)(platform, simulator).await?;
    // A failure that states no SDK was no confirmed simulator export (an older Strada.Core, or
    // a builder never reached): the ordinary build is judged.
    let said = &asked.said;
    if said.ran
        && said.ok != Some(true)
        && said.ios_sdk.is_none()
        && said.builder_exit_code != Some(NO_BUILD_SUPPORT_EXIT)
    {
        let answered = ordinary().await?;
        return judge(platform, answered, project);
    }
    Ok(match judge(platform, asked, project)? {
        Attempt::Not { outcome, why, .. } => Attempt::Not {
            outcome,
            why,
            simulator_sdk: true,
        },
        built @ Attempt::Built { .. } => built,
    })
}

fn judge(
    platform: MobilePlatform,
    answered: TicketedBuild,
    project: &PlayerBuildEvidence,
) -> Result<Attempt, Error> {
    let built = answered.built;
    let mut reasons = JsString::new();
    for (i, reason) in built.reasons.iter().flatten().take(4).enumerate() {
        if i > 0 {
            reasons.push_str("; ");
        }
        reasons.push(reason);
    }
    let told = if !reasons.is_empty() {
        reasons
    } else {
        built
            .detail
            .clone()
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| JsString::from("no reason recorded"))
    };
    let why = one_line(&told, Some(600))?;
    let not = |outcome, why| {
        Ok(Attempt::Not {
            outcome,
            why,
            simulator_sdk: false,
        })
    };
    if !built.ran {
        return not(Failure::NotBuilt, why);
    }
    if built.ok != Some(true) {
        let outcome = if built.builder_exit_code == Some(NO_BUILD_SUPPORT_EXIT) {
            Failure::NoModule
        } else {
            Failure::Failed
        };
        return not(outcome, why);
    }
    let own = built.artifact_path.as_ref().filter(|path| {
        !project
            .artifacts
            .iter()
            .flatten()
            .any(|a| a.artifact_path == **path)
    });
    let satisfies = |path: &JsString| {
        build_satisfies_target(
            Some(platform.as_str()),
            built
                .target
                .as_ref()
                .map(JsString::to_string_lossy)
                .as_deref(),
            Some(&path.to_string_lossy()),
        )
    };
    if let Some(path) = own
        && satisfies(path)?
    {
        return Ok(Attempt::Built {
            artifact_path: path.clone(),
            ios_sdk: built.ios_sdk.clone(),
        });
    }
    let mut why =
        JsString::from(format!("the build asked for {} and produced ", platform.as_str()).as_str());
    match built.target.as_ref().or(built.artifact_path.as_ref()) {
        Some(produced) => why.push(produced),
        None => why.push_str("an unnamed artifact"),
    }
    not(Failure::Failed, why)
}

fn failed_phone(build: Option<&PlayerBuildEvidence>) -> Option<&PhoneBuildRecord> {
    build?
        .phone_build
        .as_ref()
        .filter(|p| p.outcome == PhoneBuildOutcome::Failed)
}

fn why_of(phone: &PhoneBuildRecord) -> JsString {
    phone
        .why
        .clone()
        .unwrap_or_else(|| JsString::from("undefined"))
}

fn text(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

fn units(s: &str) -> Vec<u16> {
    crate::units::units(s)
}

/// The missing proof a phone build that failed for the game's reasons is.
#[must_use]
pub fn phone_build_proofs(build: Option<&PlayerBuildEvidence>) -> Vec<JsString> {
    let Some(phone) = failed_phone(build) else {
        return Vec::new();
    };
    let mut proof = JsString::from(
        format!(
            "the design asks for a phone build and the {} one failed: ",
            phone.platform.as_str()
        )
        .as_str(),
    );
    proof.push(&why_of(phone));
    vec![proof.slice(0, Some(220))]
}

fn how_built(phone: &PhoneBuildRecord) -> String {
    let sdk = if phone.simulator_sdk == Some(true) {
        ", iosSdk \"simulator\""
    } else {
        ""
    };
    format!(
        "unity_build_player target \"{}\"{sdk}",
        phone.platform.as_str()
    )
}

/// What the next attempt is told about it.
#[must_use]
pub fn phone_build_clause(build: Option<&PlayerBuildEvidence>) -> JsString {
    let Some(phone) = failed_phone(build) else {
        return JsString::new();
    };
    let head = format!(
        "\nPHONE BUILD FAILED: the design asks for a phone or tablet and names no system, so the campaign built {} ({}) beside the project's own build and it did not produce a runnable player: ",
        phone.platform.as_str(),
        how_built(phone)
    );
    text(&[
        &units(&head),
        why_of(phone).units(),
        &units(
            ". Fix what it names and run that build until it reports the artifact's path and size.",
        ),
    ])
}

/// The delivery report's lines: what the document left open and what was chosen.
#[must_use]
pub fn phone_build_lines(build: Option<&PlayerBuildEvidence>) -> Vec<JsString> {
    let Some(phone) = build.and_then(|b| b.phone_build.as_ref()) else {
        return Vec::new();
    };
    let asks = "PHONE PLATFORM: the design asks for a phone or tablet and names no system";
    let platform = phone.platform.as_str();
    let mut without = JsString::new();
    if let Some(missing) = phone.missing.as_ref().filter(|m| !m.is_empty()) {
        without.push_str(" Not built: ");
        for (i, m) in missing.iter().enumerate() {
            if i > 0 {
                without.push_str(" | ");
            }
            without.push(m);
        }
        without.push_str(". Add the Build Support module in Unity Hub > Installs > Add modules.");
    }
    let line = match phone.outcome {
        PhoneBuildOutcome::Project => JsString::from(
            format!(
                "{asks}; the project's own build is already for {platform}, so that is the one."
            )
            .as_str(),
        ),
        PhoneBuildOutcome::Built => {
            let simulator = if phone.simulator_sdk == Some(true) {
                " It is a simulator export, not one for a phone or a store: for a phone, set CAMPAIGN_DEVICE_ID to its id and deliver again."
            } else {
                ""
            };
            let head = format!(
                "{asks}, so {platform} was chosen and built beside the project's own build.{simulator}"
            );
            text(&[&units(&head), without.units()])
        }
        PhoneBuildOutcome::Failed => {
            let head = format!("{asks}; {platform} was chosen and its build FAILED: ");
            text(&[
                &units(&head),
                why_of(phone).units(),
                &units("."),
                without.units(),
            ])
        }
        PhoneBuildOutcome::NotBuilt => {
            let head = units(&format!("{asks}, and NO PHONE BUILD was made."));
            match &phone.why {
                None => text(&[&head, without.units(), &units(" Then deliver again.")]),
                Some(why) => text(&[
                    &head,
                    without.units(),
                    &units(&format!(" The {platform} build could not run: ")),
                    why.units(),
                    &units(&format!(
                        ". To get it, fix that and build with {}.",
                        how_built(phone)
                    )),
                ]),
            }
        }
    };
    vec![line]
}
