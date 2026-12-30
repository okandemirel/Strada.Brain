//! What the delivery gate measures: the player build, the built player's runs, the sessions they
//! cover, the editor play-through and the frame sent with a report.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_acceptance::campaign::batch_plan::{BatchPlan, BatchPlanInput, plan_session_batch};
use sb_acceptance::campaign::device_run::{MobilePlatform, OnDecision, TicketRun, TicketValue};
use sb_acceptance::campaign::evidence_ledger::artifact_digest;
use sb_acceptance::campaign::gdd_claims::{
    ClaimKind, OutcomeRule, document_requires_an_outcome, extract_action_budget,
    extract_numeric_claims, extract_session_allowance_seconds, finished_session_indices,
};
use sb_acceptance::campaign::gdd_platform::{
    BuildTarget, artifact_is_foreign, build_satisfies_target, gdd_platform, host_target,
};
use sb_acceptance::campaign::model::{ArtifactPerf, PlayerRun, VerifiedSessions};
use sb_acceptance::campaign::playthrough_verdict::{
    PLAYER_PLAYTHROUGH_VERDICT_REL, PLAYTHROUGH_VERDICT_REL, ScenarioPlaythroughEvidence,
    describe_playthrough, read_playthrough_verdict,
};
use sb_acceptance::campaign::playthrough_worst_perf::with_worst_perf;
use sb_acceptance::campaign::producer_evidence::{
    EvidenceDecision, EvidenceKind, EvidenceMedium, MAX_SESSIONS_PER_RUN, RequestedSessions,
    sessions_requested,
};
use sb_acceptance::campaign::types::{BuildArtifact, PlayerBuildEvidence};
use sb_acceptance::campaign::types::{PlaythroughEvidence, PlaythroughPerf};
use sb_acceptance::campaign::visual_conformance::{frame_media_type, select_gameplay_frame};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::core::bootstrap_stages::stage_runtime::PlayerRunSpec;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_rt::{Task, date_now, start};

use super::assign::assign_milestone;
use super::coverage::{max2, min2};
use super::manager::{PlayerDispatch, RunPlayer, warn};
use super::part3_calls::TicketBinding;
use super::player_verification::{MAX_PLAYER_ROUNDS_PER_GATE, not_a_player_here, unrunnable_here};
use super::project_repo::attempt_run_id;
use super::repo::math_max;
use super::{CampaignCell, CampaignManager};
use crate::Error;
use crate::campaign::phone_build::{
    BuildRun, PhoneBuildContext, PlatformBuild, TicketedPlatformBuild, kept_project_target,
    process_platform, ticketed_build, with_phone_build,
};

/// What `measurePlayerRun` answers.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PlayerRunMeasured {
    pub verdict: ScenarioPlaythroughEvidence,
    pub unrunnable_here: Option<JsString>,
    pub missing_runner: Option<JsString>,
}

impl PlayerRunMeasured {
    fn unmeasured(missing_runner: Option<JsString>) -> Self {
        PlayerRunMeasured {
            missing_runner,
            ..PlayerRunMeasured::default()
        }
    }
}

/// Why the rounds of one artifact ended with no verdict to use.
enum Refusal {
    /// The previous verdict could not be cleared.
    Stale(String),
    Receipt(JsString),
    Substituted(JsString),
    /// This machine cannot execute the artifact.
    Foreign(JsString),
    GreenAfterFailure(JsString),
}

/// The rounds of one artifact that ran to an end.
struct Rounds {
    verdict: ScenarioPlaythroughEvidence,
    /// What the last run threw.
    failure: Option<JsString>,
}

fn joined(head: &str, tail: &JsString) -> JsString {
    let mut out = JsString::from(head);
    out.push(tail);
    out
}

fn cut(text: &JsString, units: i64) -> JsString {
    text.slice(0, Some(units))
}

/// `UNRUNNABLE_HERE_RE.test(why) || NOT_A_PLAYER_HERE_RE.test(why)`, and the artifact is for
/// another machine.
fn cannot_run_here(why: Option<&JsString>, artifact: &JsString) -> Result<bool, Error> {
    let Some(why) = why else {
        return Ok(false);
    };
    Ok(
        (unrunnable_here(why.units())? || not_a_player_here(why.units())?)
            && artifact_is_foreign(Some(&artifact.to_string_lossy()), host_target())?,
    )
}

/// `rmSync(at, { force: true })` and what is left there: why the previous verdict is not gone.
fn clear_verdict(project_root: &str) -> Option<String> {
    let at = sb_js::path::join(&[project_root, PLAYER_PLAYTHROUGH_VERDICT_REL]);
    let removed = match fs::symlink_metadata(&at) {
        Ok(found) if found.is_dir() => Err(format!(
            "Path is a directory: rm returned EISDIR (is a directory) {at}"
        )),
        Ok(_) => match fs::remove_file(&at) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}, unlink '{at}'", sb_log::node_fs::reason(&e)))
            }
            _ => Ok(()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}, lstat '{at}'", sb_log::node_fs::reason(&e))),
    };
    if let Err(message) = removed {
        return Some(format!(
            "the previous verdict at {PLAYER_PLAYTHROUGH_VERDICT_REL} could not be removed ({message})"
        ));
    }
    std::path::Path::new(&at)
        .exists()
        .then(|| format!("the previous verdict at {PLAYER_PLAYTHROUGH_VERDICT_REL} is still there"))
}

/// `seen` folded into `perf`: the worst of each number.
fn worst_of(seen: Option<&ArtifactPerf>, perf: &PlaythroughPerf) -> ArtifactPerf {
    ArtifactPerf {
        avg_fps: min2(seen.and_then(|s| s.avg_fps), perf.avg_fps),
        worst_frame_ms: max2(seen.and_then(|s| s.worst_frame_ms), perf.worst_frame_ms),
        boot_seconds: max2(seen.and_then(|s| s.boot_seconds), perf.boot_seconds),
    }
}

fn entry<'a, V>(map: Option<&'a Vec<(String, V)>>, key: &str) -> Option<&'a V> {
    map?.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// `{ ...map, [key]: value }`.
fn with_entry<V: Clone>(map: Option<&Vec<(String, V)>>, key: &str, value: V) -> Vec<(String, V)> {
    let mut out = map.cloned().unwrap_or_default();
    match out.iter_mut().find(|(k, _)| k == key) {
        Some(held) => held.1 = value,
        None => out.push((key.to_owned(), value)),
    }
    out
}

fn level_count_claimed(text: &JsString) -> Result<bool, Error> {
    Ok(extract_numeric_claims(text)?
        .claims
        .iter()
        .any(|c| c.kind == ClaimKind::LevelCount))
}

/// What the ticketed calls of one build share.
#[derive(Clone)]
struct BuildTickets {
    manager: Rc<CampaignManager>,
    campaign: Option<CampaignCell>,
}

impl BuildTickets {
    fn current_milestone(&self) -> Option<String> {
        self.campaign.as_ref()?.with(|c| {
            super::ledger_pass::index_of(c.current_milestone)
                .and_then(|at| c.milestones.get(at))
                .map(|m| m.spec.id.clone())
        })
    }

    /// `ticketed(target, make)`.
    fn ticketed(
        &self,
        target: Option<String>,
        make: BuildRun,
    ) -> Task<Result<crate::campaign::phone_build::TicketedBuild, AppError>> {
        let this = self.clone();
        start(async move {
            let dispatcher = this.clone();
            let refuser = this.manager.clone();
            Ok(ticketed_build(
                move |run: TicketRun, on_decision: OnDecision| {
                    start(async move {
                        let milestone = dispatcher.current_milestone();
                        let value = dispatcher
                            .manager
                            .call_under_ticket(
                                dispatcher.campaign.as_ref(),
                                milestone.as_deref(),
                                TicketBinding {
                                    kind: EvidenceKind::PlayerBuild,
                                    medium: EvidenceMedium::Builder,
                                    target: target.as_deref().map(JsString::from),
                                    artifact_path: None,
                                    requested_sessions: None,
                                },
                                Box::new(move |run_id: String| {
                                    Box::pin(async move {
                                        let got = run(run_id).await?;
                                        Ok((got.value, got.receipt))
                                    })
                                }),
                                Box::new(move |decision| on_decision(decision)),
                            )
                            .await
                            .map_err(Error::into_app)?;
                        match value {
                            TicketValue::Build(built) => Ok(*built),
                            TicketValue::Install(_) => {
                                Err(AppError::new("a player build answered with an install"))
                            }
                        }
                    })
                },
                |decision: Option<&EvidenceDecision>| {
                    refuser.refused_proof(decision, "player-build")
                },
                make,
            )
            .await)
        })
    }
}

impl CampaignManager {
    /// The play-through verdict for this sprint, if `unity_playthrough` ran since it began.
    pub(crate) fn measure_playthrough(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) -> ScenarioPlaythroughEvidence {
        let milestone = campaign.with(|c| {
            c.milestones
                .iter()
                .find(|m| m.spec.id == milestone_id)
                .cloned()
        });
        let Some(milestone) = milestone else {
            return ScenarioPlaythroughEvidence::default();
        };
        read_playthrough_verdict(
            &self.project_root,
            self.sprint_start_ms(&milestone),
            PLAYTHROUGH_VERDICT_REL,
            Some(&attempt_run_id(&milestone)),
            date_now(),
        )
    }

    /// The newest captured frame of the running game, sent after a delivery report. Best-effort.
    pub(crate) async fn attach_delivery_evidence(
        &self,
        campaign: &CampaignCell,
        milestone_id: &str,
    ) {
        let Some(attach) = self.attach.clone() else {
            return;
        };
        let (campaign_id, chat_id, milestone) = campaign.with(|c| {
            (
                c.id.clone(),
                c.chat_id.clone(),
                c.milestones
                    .iter()
                    .find(|m| m.spec.id == milestone_id)
                    .cloned(),
            )
        });
        let Some(milestone) = milestone else {
            return;
        };
        let sent: Result<Option<LocalFuture<'static, Result<(), AppError>>>, String> = (|| {
            let frame = select_gameplay_frame(&self.project_root, self.sprint_start_ms(&milestone))
                .map_err(|e| e.to_string())?;
            let Some(path) = frame.path.filter(|p| !p.is_empty()) else {
                return Ok(None);
            };
            let size = if std::path::Path::new(&path).exists() {
                let meta = fs::metadata(&path)
                    .map_err(|e| format!("{}, stat '{path}'", sb_log::node_fs::reason(&e)))?;
                Some(meta.len() as f64)
            } else {
                None
            };
            let mime_type = frame_media_type(&path, None).map_err(|e| e.to_string())?;
            Ok(Some(attach(
                chat_id,
                Attachment {
                    r#type: AttachmentType::Image,
                    name: sb_js::path::basename(&path).to_owned(),
                    url: Some(path),
                    data: None,
                    mime_type: Some(mime_type.to_owned()),
                    size,
                },
            )))
        })();
        let failed = match sent {
            Ok(Some(sending)) => start(sending).await.err().map(|e| e.message),
            Ok(None) => None,
            Err(message) => Some(message),
        };
        if let Some(message) = failed {
            warn(
                "Delivery evidence could not be attached",
                [
                    ("id", campaign_id.as_str().into()),
                    ("error", message.into()),
                ],
            );
        }
    }

    /// Build the player from the project root for every platform the document asks for.
    pub(crate) async fn measure_build(
        &self,
        campaign: Option<&CampaignCell>,
    ) -> Result<PlayerBuildEvidence, Error> {
        let platform = gdd_platform(self.call_gdd_text_of(campaign)?)?;
        let wanted: Vec<Option<BuildTarget>> = if platform.targets.is_empty() {
            vec![platform.target]
        } else {
            platform.targets.iter().copied().map(Some).collect()
        };
        let requested_target = platform.target.map(|t| JsString::from(t.as_str()));
        let Some(build_player) = self.build_player.clone() else {
            let requested: Vec<JsString> = platform
                .targets
                .iter()
                .filter(|t| Some(**t) != platform.target)
                .map(|t| t.as_str().into())
                .collect();
            return Ok(PlayerBuildEvidence {
                ran: false,
                detail: Some("no player builder is configured".into()),
                requested_target,
                unbuilt_targets: (!requested.is_empty()).then_some(requested),
                ..PlayerBuildEvidence::default()
            });
        };
        let tickets = BuildTickets {
            manager: self.rc(),
            campaign: campaign.cloned(),
        };
        let mut primary: Option<PlayerBuildEvidence> = None;
        let mut unbuilt: Vec<JsString> = Vec::new();
        let mut artifacts: Vec<BuildArtifact> = Vec::new();
        for target in wanted {
            let name = target.map(|t| t.as_str().to_owned());
            let make: BuildRun = {
                let (build_player, root) = (build_player.clone(), self.project_root.clone());
                let (campaign, name) = (campaign.cloned(), name.clone());
                Rc::new(move |run_id: String| {
                    let kept = match &name {
                        Some(name) => Ok(Some(name.clone())),
                        None => campaign
                            .as_ref()
                            .map_or_else(
                                || kept_project_target(None),
                                |c| c.with(|c| kept_project_target(Some(&c.milestones))),
                            )
                            .map(|t| t.map(|t| t.as_str().to_owned())),
                    };
                    match kept {
                        Ok(target) => {
                            let asked = build_player(root.clone(), target, Some(run_id));
                            start(asked)
                        }
                        Err(err) => start(std::future::ready(Err(AppError::new(err.to_string())))),
                    }
                })
            };
            let built = tickets.ticketed(name.clone(), make).await?.built;
            // A build that succeeded but named a DIFFERENT platform has not built this one.
            let built_target = built.target.as_ref().map(JsString::to_string_lossy);
            let artifact = built.artifact_path.as_ref().map(JsString::to_string_lossy);
            let proves = built.ran
                && built.ok == Some(true)
                && build_satisfies_target(
                    name.as_deref(),
                    built_target.as_deref(),
                    artifact.as_deref(),
                )?;
            if let Some(name) = &name
                && !proves
            {
                unbuilt.push(name.as_str().into());
            }
            if proves && let Some(path) = built.artifact_path.as_ref().filter(|p| !p.is_empty()) {
                // TWO TARGETS CANNOT OWN ONE ARTIFACT.
                if artifacts.iter().any(|a| a.artifact_path == *path) {
                    if let Some(name) = &name {
                        unbuilt.push(name.as_str().into());
                    }
                    let target = name
                        .as_deref()
                        .map_or(sb_js::json::Value::Undefined, Into::into);
                    warn(
                        "Two targets name one artifact path — the later one is not a build of its own",
                        [("target", target), ("artifactPath", path.clone().into())],
                    );
                } else {
                    artifacts.push(BuildArtifact {
                        target: name
                            .as_deref()
                            .map(JsString::from)
                            .or_else(|| built.target.clone()),
                        artifact_path: path.clone(),
                        ios_sdk: built.ios_sdk.clone().filter(|s| !s.is_empty()),
                    });
                }
            }
            if primary.is_none() {
                // The FIRST requested target carries the artifact.
                primary = Some(match &name {
                    Some(name) if built.ran && built.ok == Some(true) && !proves => {
                        let mut reasons = built.reasons.clone().unwrap_or_default();
                        let mut reason = JsString::from(
                            format!("the build asked for {name} and produced ").as_str(),
                        );
                        match built.target.as_ref().or(built.artifact_path.as_ref()) {
                            Some(produced) => reason.push(produced),
                            None => reason.push_str("an unnamed artifact"),
                        }
                        reasons.push(reason);
                        PlayerBuildEvidence {
                            ok: Some(false),
                            reasons: Some(reasons),
                            ..built.clone()
                        }
                    }
                    _ => built,
                });
            }
        }
        let mut project = primary.unwrap_or_else(|| PlayerBuildEvidence {
            ran: false,
            detail: Some("no build was attempted".into()),
            ..PlayerBuildEvidence::default()
        });
        if requested_target.is_some() {
            project.requested_target = requested_target;
        }
        if !unbuilt.is_empty() {
            project.unbuilt_targets = Some(unbuilt);
        }
        if !artifacts.is_empty() {
            project.artifacts = Some(artifacts);
        }
        let ticketed: TicketedPlatformBuild = {
            let tickets = tickets.clone();
            Rc::new(move |platform: MobilePlatform, make: BuildRun| {
                tickets.ticketed(Some(platform.as_str().to_owned()), make)
            })
        };
        let build: PlatformBuild = {
            let (build_player, root) = (build_player.clone(), self.project_root.clone());
            Rc::new(move |platform: MobilePlatform, run_id: String| {
                let asked = build_player(
                    root.clone(),
                    Some(platform.as_str().to_owned()),
                    Some(run_id),
                );
                start(asked)
            })
        };
        let context = PhoneBuildContext {
            gdd_text: self.call_gdd_text_of(campaign)?,
            project_root: self.project_root.clone(),
            installer: self.device_installer.clone(),
            build,
            ticketed,
            host: process_platform(),
        };
        let beside = match campaign {
            Some(cell) => cell.with(|c| {
                let Some(at) = super::ledger_pass::index_of(c.current_milestone) else {
                    return with_phone_build(project, None, context);
                };
                c.freeze_milestone_order();
                let beside = with_phone_build(project, c.milestones.get_mut(at), context);
                // Many a build assigns nothing, and then no place is kept.
                if let Some(m) = c.milestones.get(at)
                    && m.evidence.project_build_target.is_some()
                {
                    c.order_milestone_keys(at, &["projectBuildTarget"]);
                }
                beside
            }),
            None => with_phone_build(project, None, context),
        };
        beside.await
    }

    /// What the document's own numbers allow this run.
    pub(crate) fn player_run_spec(
        &self,
        campaign: Option<&CampaignCell>,
        artifact_path: Option<&str>,
    ) -> Result<PlayerRunSpec, Error> {
        let mut spec = PlayerRunSpec::default();
        let Some(text) = self.call_gdd_text_of(campaign)? else {
            return Ok(spec);
        };
        if sb_js::trim_units(text.units()).is_empty() {
            return Ok(spec);
        }
        // WHETHER A SESSION MUST END: the document decides.
        if document_requires_an_outcome(Some(&text))? {
            spec.outcome_required = Some(true);
        }
        let claims = extract_numeric_claims(&text)?.claims;
        let longest = |kind: ClaimKind| {
            claims
                .iter()
                .filter(|c| c.kind == kind)
                .fold(0.0, |max, c| math_max(max, c.value))
        };
        // EVERY duration the document states, floor or ceiling.
        let longest_session = math_max(
            longest(ClaimKind::SessionSeconds),
            extract_session_allowance_seconds(&text)?.unwrap_or(0.0),
        );
        if longest_session > 0.0 {
            spec.deadline_seconds = Some((longest_session * 1.5).ceil() + 15.0);
        }
        let boot = longest(ClaimKind::BootSeconds);
        if boot > 0.0 {
            spec.boot_deadline_seconds = Some(math_max(30.0, (boot * 2.0).ceil()));
        }
        // HOW LONG THE RUNNER MAY KEEP ACTING.
        let stated = extract_action_budget(&text)?;
        let budget = math_max(
            math_max(60.0, stated.map_or(0.0, |s| (s * 1.5).ceil())),
            spec.deadline_seconds.map_or(0.0, |s| (s / 2.0).ceil()),
        );
        if budget > 60.0 || stated.is_some() {
            spec.max_actions = Some(budget);
        }
        // THE BATCH PLAN. A plan that fits nothing is not sent.
        let plan = plan_session_batch(&BatchPlanInput {
            catalogue: self.last_observed_session_count(campaign, artifact_path),
            played: self.verified_sessions_for(campaign, artifact_path),
            round_seconds: (longest_session > 0.0).then_some(longest_session),
            deadline_seconds: spec.deadline_seconds,
            boot_seconds: spec.boot_deadline_seconds,
        });
        let request = match plan {
            BatchPlan::Unfit { reason } => {
                spec.unfit = Some(reason);
                return Ok(spec);
            }
            BatchPlan::Discover(request)
            | BatchPlan::Batch(request)
            | BatchPlan::Covered(request) => request,
        };
        if let Some(trimmed) = request.trimmed {
            spec.trimmed = Some(trimmed);
            spec.deadline_seconds = Some(request.deadline_seconds);
        }
        // Every level the document claims, not just the first.
        if claims.iter().any(|c| c.kind == ClaimKind::LevelCount) {
            spec.sessions = Some(request.sessions);
        }
        Ok(spec)
    }

    fn verified_of(campaign: Option<&CampaignCell>) -> Option<VerifiedSessions> {
        campaign?.with(|c| c.delivery.verified_sessions.clone())
    }

    /// How many sessions the game's own catalogue holds, as the last answered run reported it.
    pub(crate) fn last_observed_session_count(
        &self,
        campaign: Option<&CampaignCell>,
        artifact_path: Option<&str>,
    ) -> Option<f64> {
        let stored = Self::verified_of(campaign);
        let catalogue = stored
            .as_ref()
            .and_then(|s| s.catalogue_by_artifact.as_ref());
        if let Some(path) = artifact_path {
            // A NAMED ARTIFACT HAS ITS OWN CATALOGUE OR NONE.
            let digest = artifact_digest(Some(path))?;
            return entry(catalogue, &digest).copied();
        }
        if catalogue.is_some() {
            let digest = self.last_artifact_digest(campaign)?;
            return entry(catalogue, &digest).copied();
        }
        // Rows from before the per-artifact record: the last count any run gave.
        campaign?.with(|c| {
            c.milestones.iter().rev().find_map(|m| {
                [
                    &m.evidence.player_playthrough,
                    &m.evidence.playthrough_verdict,
                ]
                .into_iter()
                .find_map(|evidence| {
                    evidence
                        .as_ref()
                        .filter(|e| e.found)
                        .and_then(|e| e.session_count)
                        .filter(|n| n.fract() == 0.0 && *n > 0.0)
                })
            })
        })
    }

    /// The sessions already played to an outcome on the artifact this delivery is about.
    pub(crate) fn verified_sessions_for(
        &self,
        campaign: Option<&CampaignCell>,
        artifact_path: Option<&str>,
    ) -> Vec<f64> {
        let Some(stored) = Self::verified_of(campaign) else {
            return Vec::new();
        };
        let Some(digest) =
            artifact_digest(artifact_path).or_else(|| self.last_artifact_digest(campaign))
        else {
            return Vec::new();
        };
        // PER ARTIFACT.
        if let Some(own) = entry(stored.by_artifact.as_ref(), &digest) {
            return own.clone();
        }
        if digest == stored.artifact {
            stored.indices
        } else {
            Vec::new()
        }
    }

    /// The digest of the artifact the last build produced, when it named one.
    pub(crate) fn last_artifact_digest(&self, campaign: Option<&CampaignCell>) -> Option<String> {
        let path = campaign?.with(|c| {
            c.milestones.iter().rev().find_map(|m| {
                m.evidence
                    .build_verdict
                    .as_ref()
                    .and_then(|b| b.artifact_path.clone())
            })
        })?;
        artifact_digest(Some(&path.to_string_lossy()))
    }

    /// Remember the sessions this run played to an outcome, against the artifact it played.
    pub(crate) fn remember_verified_sessions(
        &self,
        campaign: Option<&CampaignCell>,
        artifact_path: Option<&str>,
        evidence: &PlaythroughEvidence,
    ) -> Result<(), Error> {
        let Some(cell) = campaign else {
            return Ok(());
        };
        let Some(digest) = artifact_digest(artifact_path) else {
            return Ok(());
        };
        let text = self.call_gdd_text_of(campaign)?;
        let finished = finished_session_indices(
            Some(evidence),
            OutcomeRule {
                outcome_required: Some(document_requires_an_outcome(text)?),
            },
        );
        if finished.is_empty() {
            return Ok(());
        }
        let mut merged = self.verified_sessions_for(campaign, artifact_path);
        merged.extend(finished);
        let mut unique: Vec<f64> = Vec::new();
        for index in merged {
            if !unique.contains(&index) {
                unique.push(index);
            }
        }
        unique.sort_by(f64::total_cmp);
        let stored = Self::verified_of(campaign);
        let held = stored.as_ref();
        let count = evidence
            .session_count
            .filter(|n| n.fract() == 0.0 && *n >= 1.0);
        let catalogue = held.and_then(|s| s.catalogue_by_artifact.as_ref());
        let catalogue_by_artifact = match count {
            Some(count) => with_entry(catalogue, &digest, count),
            None => catalogue.cloned().unwrap_or_default(),
        };
        // …AND THE WORST TIMING SEEN ON IT.
        let perf = held.and_then(|s| s.perf_by_artifact.as_ref());
        let seen = entry(perf, &digest);
        let worst = match &evidence.perf {
            None => seen.cloned(),
            Some(now) => Some(worst_of(seen, now)),
        };
        let perf_by_artifact = match worst.filter(|w| {
            w.avg_fps.is_some() || w.worst_frame_ms.is_some() || w.boot_seconds.is_some()
        }) {
            Some(worst) => Some(with_entry(perf, &digest, worst)),
            None => perf.cloned(),
        };
        let next = VerifiedSessions {
            artifact: digest.clone(),
            by_artifact: Some(with_entry(
                held.and_then(|s| s.by_artifact.as_ref()),
                &digest,
                unique.clone(),
            )),
            indices: unique,
            catalogue_by_artifact: (!catalogue_by_artifact.is_empty())
                .then_some(catalogue_by_artifact),
            perf_by_artifact,
        };
        cell.with(|c| c.delivery.verified_sessions = Some(next));
        Ok(())
    }

    /// How many sessions one run asks for, from the very spec it is dispatched with.
    pub(crate) fn sessions_one_run_asks_for(
        &self,
        campaign: Option<&CampaignCell>,
    ) -> Result<f64, Error> {
        let spec = self.player_run_spec(campaign, None)?;
        Ok(match sessions_requested(spec.sessions.as_deref()) {
            RequestedSessions::All => MAX_SESSIONS_PER_RUN,
            RequestedSessions::List(list) => math_max(1.0, list.len() as f64),
        })
    }

    /// The verdict with the worst timing this artifact has shown across gates folded in.
    fn with_remembered_worst_perf(
        &self,
        campaign: Option<&CampaignCell>,
        artifact_path: Option<&str>,
        mut verdict: ScenarioPlaythroughEvidence,
    ) -> ScenarioPlaythroughEvidence {
        let Some(digest) = artifact_digest(artifact_path) else {
            return verdict;
        };
        let stored = Self::verified_of(campaign);
        let seen = entry(
            stored.as_ref().and_then(|s| s.perf_by_artifact.as_ref()),
            &digest,
        );
        let (Some(seen), Some(perf)) = (seen, verdict.evidence.perf.as_mut()) else {
            return verdict;
        };
        let worst = worst_of(Some(seen), perf);
        perf.avg_fps = worst.avg_fps.or(perf.avg_fps);
        perf.worst_frame_ms = worst.worst_frame_ms.or(perf.worst_frame_ms);
        perf.boot_seconds = worst.boot_seconds.or(perf.boot_seconds);
        verdict
    }

    /// The next sessions nobody has played on this artifact, when the document claims a level
    /// count and the game holds more than was played.
    pub(crate) fn next_primary_batch(
        &self,
        campaign: Option<&CampaignCell>,
        artifact_path: Option<&str>,
        verdict: &PlaythroughEvidence,
        spec: &PlayerRunSpec,
    ) -> Result<Option<String>, Error> {
        let Some(text) = self.call_gdd_text_of(campaign)? else {
            return Ok(None);
        };
        if !level_count_claimed(&text)? {
            return Ok(None);
        }
        let Some(catalogue) = verdict
            .session_count
            .filter(|n| n.fract() == 0.0 && *n >= 1.0)
        else {
            return Ok(None);
        };
        let done = self.verified_sessions_for(campaign, artifact_path);
        if done.is_empty() {
            return Ok(None);
        }
        let plan = plan_session_batch(&BatchPlanInput {
            catalogue: Some(catalogue),
            played: done,
            round_seconds: None,
            deadline_seconds: spec.deadline_seconds,
            boot_seconds: spec.boot_deadline_seconds,
        });
        Ok(match plan {
            BatchPlan::Batch(request) => Some(request.sessions),
            _ => None,
        })
    }

    /// The rounds of one artifact: batch after batch until the catalogue is covered, a run fails
    /// or the round budget is spent. `warned` says a run that threw is logged.
    #[allow(clippy::too_many_arguments)]
    async fn player_rounds(
        &self,
        run_player: &RunPlayer,
        campaign: Option<&CampaignCell>,
        milestone_id: &str,
        artifact: &JsString,
        target: Option<&JsString>,
        mut spec: PlayerRunSpec,
        warned: bool,
    ) -> Result<Result<Rounds, Refusal>, Error> {
        let path = artifact.to_string_lossy();
        let mut verdict;
        let mut failure;
        let mut rounds: Vec<PlaythroughEvidence> = Vec::new();
        let mut round = 1;
        loop {
            let since = date_now();
            failure = None;
            // THE FILE IS ONE FILE: cleared before each run.
            if let Some(stale) = clear_verdict(&self.project_root) {
                return Ok(Err(Refusal::Stale(stale)));
            }
            let decision: Rc<RefCell<Option<EvidenceDecision>>> = Rc::default();
            // THE ID THE PRODUCER WAS GIVEN.
            let run_id: Rc<RefCell<Option<String>>> = Rc::default();
            {
                let (this, cell, id) = (self.rc(), campaign.cloned(), milestone_id.to_owned());
                let (root, artifact, target) =
                    (self.project_root.clone(), artifact.clone(), target.cloned());
                let binding = TicketBinding {
                    kind: EvidenceKind::Playthrough,
                    medium: EvidenceMedium::Player,
                    target: target.clone(),
                    artifact_path: Some(artifact.clone()),
                    requested_sessions: Some(sessions_requested(spec.sessions.as_deref())),
                };
                let (spec, run_id_out, decided) = (spec.clone(), run_id.clone(), decision.clone());
                let run_player = run_player.clone();
                let ran = start(async move {
                    this.call_under_ticket(
                        cell.as_ref(),
                        Some(&id),
                        binding,
                        Box::new(move |ticket: String| {
                            Box::pin(async move {
                                *run_id_out.borrow_mut() = Some(ticket.clone());
                                let played = run_player(
                                    root,
                                    artifact,
                                    Some(spec),
                                    Some(PlayerDispatch {
                                        run_id: ticket,
                                        target: target.as_ref().map(JsString::to_string_lossy),
                                    }),
                                )
                                .await?;
                                Ok(((), played.and_then(|p| p.receipt)))
                            })
                        }),
                        Box::new(move |d| *decided.borrow_mut() = Some(d)),
                    )
                    .await
                    .map_err(Error::into_app)
                })
                .await;
                if let Err(err) = ran {
                    let message = JsString::from(err.message.as_str());
                    if warned {
                        warn(
                            "The built player could not be played",
                            [
                                ("milestone", milestone_id.into()),
                                ("error", message.clone().into()),
                            ],
                        );
                    }
                    failure = Some(message);
                }
            }
            let decision = decision.borrow().clone();
            // A REFUSED RECEIPT IS A MISSING PROOF, before the file is even read.
            if failure.is_none()
                && let Some(refused) = self.refused_proof(decision.as_ref(), "play-through")
            {
                return Ok(Err(Refusal::Receipt(refused)));
            }
            let expected = run_id.borrow().clone().or_else(|| {
                campaign.and_then(|cell| {
                    cell.with(|c| {
                        c.milestones
                            .iter()
                            .find(|m| m.spec.id == milestone_id)
                            .map(attempt_run_id)
                    })
                })
            });
            verdict = read_playthrough_verdict(
                &self.project_root,
                since - 1000.0,
                PLAYER_PLAYTHROUGH_VERDICT_REL,
                expected.as_deref(),
                date_now(),
            );
            // THE FILE THE RECEIPT IS ABOUT.
            if let Some(substituted) = self.verdict_disagrees_with_receipt(
                decision.as_ref(),
                Some(&verdict.evidence),
                None,
            )? {
                return Ok(Err(Refusal::Substituted(substituted)));
            }
            // A FAILURE THAT IS THIS MACHINE'S LIMIT keeps its classification.
            if cannot_run_here(failure.as_ref(), artifact)?
                && let Some(why) = &failure
            {
                return Ok(Err(Refusal::Foreign(why.clone())));
            }
            if let Some(green) =
                self.green_verdict_after_failure(&verdict.evidence, failure.as_ref())
            {
                return Ok(Err(Refusal::GreenAfterFailure(green)));
            }
            let passed =
                verdict.evidence.found && verdict.evidence.ok == Some(true) && failure.is_none();
            // WHAT THIS RUN ADDED TO THE COVERAGE, from a run that passed.
            if passed {
                self.remember_verified_sessions(campaign, Some(&path), &verdict.evidence)?;
            }
            if verdict.evidence.found {
                rounds.push(verdict.evidence.clone());
            }
            let next = if passed && round < MAX_PLAYER_ROUNDS_PER_GATE {
                self.next_primary_batch(campaign, Some(&path), &verdict.evidence, &spec)?
            } else {
                None
            };
            let Some(next) = next else {
                break;
            };
            spec.sessions = Some(next);
            round += 1;
        }
        // EVERY ROUND'S TIMING, not the last one's.
        if verdict.evidence.found && rounds.len() > 1 {
            verdict.evidence = with_worst_perf(&verdict.evidence, &rounds);
        }
        if verdict.evidence.found {
            verdict = self.with_remembered_worst_perf(campaign, Some(&path), verdict);
        }
        if verdict.evidence.found && spec.trimmed.is_some() {
            verdict.evidence.allowance_note = spec.trimmed.clone();
        }
        Ok(Ok(Rounds { verdict, failure }))
    }

    /// One secondary target: its own cursor, its own rounds, its own coverage.
    async fn measure_other(
        &self,
        run_player: &RunPlayer,
        campaign: Option<&CampaignCell>,
        milestone_id: &str,
        other: &BuildArtifact,
    ) -> Result<PlayerRun, Error> {
        let not_measured = |detail: JsString| PlayerRun {
            target: other.target.clone(),
            artifact_path: Some(other.artifact_path.clone()),
            ok: false,
            detail,
            evidence: None,
        };
        let artifact = &other.artifact_path;
        let spec = self.player_run_spec(campaign, Some(&artifact.to_string_lossy()))?;
        if let Some(unfit) = &spec.unfit {
            return Ok(not_measured(joined(
                "not measured: ",
                &unfit.as_str().into(),
            )));
        }
        let ran = self
            .player_rounds(
                run_player,
                campaign,
                milestone_id,
                artifact,
                other.target.as_ref(),
                spec,
                false,
            )
            .await?;
        let rounds = match ran {
            Ok(rounds) => rounds,
            Err(Refusal::Stale(stale)) => {
                return Ok(not_measured(joined("not run: ", &stale.as_str().into())));
            }
            Err(
                Refusal::Receipt(why) | Refusal::Substituted(why) | Refusal::GreenAfterFailure(why),
            ) => return Ok(not_measured(joined("not measured: ", &why))),
            Err(Refusal::Foreign(why)) => {
                return Ok(not_measured(joined("cannot run here: ", &cut(&why, 120))));
            }
        };
        let theirs = rounds.verdict;
        let why = rounds.failure;
        // The producer's own refusal reads as unplayable here, not as a broken game.
        let foreign = !theirs.evidence.found && cannot_run_here(why.as_ref(), artifact)?;
        let detail = match &why {
            Some(why) if foreign => joined("cannot run here: ", &cut(why, 120)),
            _ if theirs.evidence.found => cut(&describe_playthrough(Some(&theirs)), 160),
            Some(why) => joined("no verdict: ", &cut(why, 120)),
            None => "no verdict".into(),
        };
        Ok(PlayerRun {
            target: other.target.clone(),
            artifact_path: Some(artifact.clone()),
            ok: theirs.evidence.found && theirs.evidence.ok == Some(true),
            detail,
            evidence: theirs.evidence.found.then_some(theirs.evidence),
        })
    }

    /// Play every artifact the campaign just built and read each verdict back.
    pub(crate) async fn measure_player_run(
        &self,
        campaign: Option<&CampaignCell>,
        milestone_id: &str,
        build: &PlayerBuildEvidence,
    ) -> Result<PlayerRunMeasured, Error> {
        // A runner this deployment never configured is a missing proof that names its cause.
        let Some(run_player) = self.run_player.clone() else {
            return Ok(PlayerRunMeasured::unmeasured(Some(
                "no player runner is configured".into(),
            )));
        };
        let Some(artifact) = build.artifact_path.as_ref().filter(|p| !p.is_empty()) else {
            return Ok(PlayerRunMeasured::unmeasured(None));
        };
        let path = artifact.to_string_lossy();
        let spec = self.player_run_spec(campaign, Some(&path))?;
        // A PLAN THAT FITS NOTHING IS NOT DISPATCHED.
        if let Some(unfit) = &spec.unfit {
            return Ok(PlayerRunMeasured::unmeasured(Some(unfit.as_str().into())));
        }
        // ONE RUN PER ARTIFACT.
        let mut seen: Vec<&JsString> = vec![artifact];
        let mut others: Vec<&BuildArtifact> = Vec::new();
        for other in build.artifacts.iter().flatten() {
            if !seen.contains(&&other.artifact_path) {
                seen.push(&other.artifact_path);
                others.push(other);
            }
        }
        // REBUILT EVERY MEASUREMENT.
        if let Some(cell) = campaign {
            cell.with(|c| {
                assign_milestone(c, milestone_id, &["playerRunsByTarget"], |m| {
                    m.evidence.player_runs_by_target = None;
                });
            });
        }
        let ran = self
            .player_rounds(
                &run_player,
                campaign,
                milestone_id,
                artifact,
                build.target.as_ref(),
                spec,
                true,
            )
            .await?;
        let rounds = match ran {
            Ok(rounds) => rounds,
            Err(Refusal::Stale(stale)) => {
                return Ok(PlayerRunMeasured::unmeasured(Some(joined(
                    "the player was not run: ",
                    &stale.as_str().into(),
                ))));
            }
            Err(
                Refusal::Receipt(why) | Refusal::Substituted(why) | Refusal::GreenAfterFailure(why),
            ) => return Ok(PlayerRunMeasured::unmeasured(Some(why))),
            Err(Refusal::Foreign(why)) => {
                return Ok(PlayerRunMeasured {
                    unrunnable_here: Some(cut(&why, 200)),
                    ..PlayerRunMeasured::default()
                });
            }
        };
        let verdict = rounds.verdict;
        // EVERY OTHER TARGET, the same way.
        let mut per_target: Vec<PlayerRun> = Vec::new();
        for other in others {
            let (this, cell, id) = (self.rc(), campaign.cloned(), milestone_id.to_owned());
            let (other, run_player) = (other.clone(), run_player.clone());
            per_target.push(
                start(async move {
                    this.measure_other(&run_player, cell.as_ref(), &id, &other)
                        .await
                })
                .await?,
            );
        }
        if !per_target.is_empty()
            && let Some(cell) = campaign
        {
            per_target.insert(
                0,
                PlayerRun {
                    target: build
                        .target
                        .clone()
                        .or_else(|| build.requested_target.clone()),
                    artifact_path: Some(artifact.clone()),
                    ok: verdict.evidence.found && verdict.evidence.ok == Some(true),
                    detail: cut(&describe_playthrough(Some(&verdict)), 160),
                    evidence: None,
                },
            );
            cell.with(|c| {
                assign_milestone(c, milestone_id, &["playerRunsByTarget"], |m| {
                    m.evidence.player_runs_by_target = Some(per_target);
                });
            });
        }
        // An artifact this machine cannot execute is disclosed, never a refusal.
        let unrunnable = match &rounds.failure {
            Some(why) if !verdict.evidence.found && cannot_run_here(Some(why), artifact)? => {
                Some(cut(why, 200))
            }
            _ => None,
        };
        Ok(PlayerRunMeasured {
            verdict,
            unrunnable_here: unrunnable,
            missing_runner: None,
        })
    }
}
