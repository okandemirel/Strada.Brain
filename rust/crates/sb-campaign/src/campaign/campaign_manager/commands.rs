//! The chat commands: intake, amendment, the approval gate, revive, cancel and waiver.

use sb_acceptance::campaign::campaign_storage::Requester;
use sb_acceptance::campaign::model::{CampaignState, MilestoneStatus, StartedFrom};
use sb_acceptance::campaign::scope_report::{WaiverRequest, apply_waiver, row_ref};
use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::CampaignControl;
use sb_js::json::{Object, Value};
use sb_js::{JsString, js_join, trim_units};
use sb_records::history::project_history::ProjectHistoryVersion;
use sb_records::history::project_history_recorder::{
    ProjectHistoryRecorderInput, ProjectHistoryRecorderOwner, safe_record_project_history,
};
use sb_rt::{Owned, date_now, start};
use sb_security::channels::web::instance_access::{
    AccessRequest, InstanceActor, InstanceFacts, InstanceResource, InstanceRole, InstanceSurface,
    decide_instance_access,
};

use super::gdd_repository::{held_document_name, keep_gdd_text, read_gdd_file, sha256_of};
use super::intake_gate::Seed;
use super::manager::{CommandCaller, info, warn};
use super::report::capitalised;
use super::stubs_cam5::NamedGdd;
use super::transition::{current_index, joined};
use super::{CampaignCell, CampaignManager};
use crate::Error;
use crate::campaign::campaign_intake::{CampaignIntent, also_offered, detect_campaign_intent};
use crate::re::{Rx, js_regex};
use crate::units::{js, lossy};

/// Where a new campaign comes from.
#[derive(Clone, Debug)]
pub struct CampaignContext {
    pub chat_id: String,
    pub channel_type: String,
    pub user_id: String,
    pub conversation_id: Option<String>,
}

js_regex!(
    APPROVE_RE,
    r"^(evet|onay|onaylıyorum|yes|approve[ds]?|lgtm|go ahead)[.!\s]*$",
    "i"
);
// A revision is ASKED FOR, not inferred.
js_regex!(
    REVISE_RE,
    r"^(?:revise|revision|change|revize|revizyon|değiştir|degistir)\s*[:\-–—]\s*(\S[\s\S]*)$",
    "i"
);
/// The answers a gate on a document the user named takes.
pub const CONFIRM_GATE_REPLY: &str = "Reply **evet/onay** to build the game from it, or **kampanya iptal** if it is not the design — then send the build again, naming the design.";
js_regex!(
    AMEND_GDD_RE,
    r"^\/?(?:campaign\s+)?(?:amend\s+(?:the\s+)?gdd|gdd\s+amend(?:ment)?|accept\s+(?:the\s+)?gdd\s+(?:change|amendment)|gdd\s+değişikliğini\s+onayla)[.!\s]*$",
    "i"
);
js_regex!(
    REVIVE_RE,
    r"^(kampanya(yı)?\s+(devam(\s+(et(sin)?|ettir(in)?|edin|edelim))?|sürdür(ün)?)|campaign\s+(resume|retry|continue)|resume\s+campaign)(,?\s+(please|lütfen))?[.!\s]*$",
    "i"
);
js_regex!(
    CANCEL_RE,
    r"^(?:kampanya(?:yı)?\s+(?:iptal(?:\s+et)?|durdur)|campaign\s+(?:cancel|stop)|(?:cancel|stop)\s+(?:the\s+)?campaign)[.!\s]*$",
    "i"
);
js_regex!(WHITESPACE_RUN, r"\s+", "g");

const NO_GDD: &str =
    "No GDD found under docs/ — share the document or write the idea, and I'll take it from there.";

fn says(pattern: &'static crate::re::Key, text: &JsString) -> Result<bool, Error> {
    Ok(pattern.test(trim_units(text.units()))?)
}

/// The newest GDD in the repo, or the one a message named, once read.
struct Found {
    text: JsString,
    path: String,
    source: String,
}

impl CampaignManager {
    /// Idea mode: draft the GDD first, then stop at the single approval gate.
    pub fn start_from_idea(
        &self,
        ctx: &CampaignContext,
        idea_text: &JsString,
    ) -> Result<CampaignCell, Error> {
        let seed = Seed {
            idea_text: Some(idea_text.clone()),
            started_from: Some(StartedFrom::Idea),
            ..Seed::default()
        };
        let campaign = self.new_campaign(ctx, seed)?;
        self.submit_draft(&campaign, None)?;
        Ok(campaign)
    }

    /// GDD mode: the design document already exists, so there is NO approval gate. Returns the
    /// campaign at once; the plan goes on by itself.
    pub fn start_from_gdd(
        &self,
        ctx: &CampaignContext,
        gdd_text: &JsString,
        gdd_path: Option<&str>,
    ) -> Result<CampaignCell, Error> {
        let seed = Seed {
            gdd_text: Some(gdd_text.clone()),
            gdd_path: gdd_path.and_then(|path| keep_gdd_text(&self.project_root, gdd_text, path)),
            started_from: Some(StartedFrom::NamedDesign),
            ..Seed::default()
        };
        let campaign = self.new_campaign(ctx, seed)?;
        self.launch_detached(campaign.with(|c| c.id.clone()));
        Ok(campaign)
    }

    /// The newest GDD already in the repo, read.
    fn newest_gdd_in_docs(&self) -> Result<Option<Found>, Error> {
        let Some(path) = self.call_find_newest_gdd_path(None)? else {
            return Ok(None);
        };
        let text = read_gdd_file(&self.project_root, &path).filter(|t| !t.is_empty());
        Ok(text.map(|text| Found {
            text,
            source: path.clone(),
            path,
        }))
    }

    /// GDD-from-docs mode: build from the newest GDD already in the repo. A named path that
    /// cannot be read is a refusal, not a hint.
    pub fn start_from_gdd_from_docs(
        &self,
        ctx: &CampaignContext,
        preferred_path: Option<&str>,
    ) -> Result<Option<CampaignCell>, Error> {
        if let Some(preferred) = preferred_path {
            return match self.call_read_named_gdd(preferred)? {
                NamedGdd::Read { text, path, .. } => {
                    self.start_from_gdd(ctx, &text, Some(&path)).map(Some)
                }
                NamedGdd::Refusal(_) => Ok(None),
            };
        }
        match self.newest_gdd_in_docs()? {
            Some(found) => self
                .start_from_gdd(ctx, &found.text, Some(&found.path))
                .map(Some),
            None => Ok(None),
        }
    }

    /// Run before a message is read, as a command or as a reply: the campaigns it may mean
    /// are found by its chat.
    pub fn follow_requester(&self, msg: &IncomingMessage) {
        let moved = self.storage.follow_requester(Requester {
            chat_id: &msg.chat_id,
            channel_type: msg.channel_type.as_str(),
            user_id: &msg.user_id,
            conversation_id: msg.conversation_id.as_deref(),
        });
        if let Err(error) = moved {
            warn(
                "Could not move campaigns to the requester's chat",
                [
                    ("chatId", msg.chat_id.as_str().into()),
                    ("error", Error::from(error).display_name().into()),
                ],
            );
        }
    }

    /// Router entry point: approval-gate replies first, then new-campaign intent. True when
    /// the message was consumed by the campaign layer.
    pub async fn try_handle_incoming(&self, msg: &IncomingMessage) -> Result<bool, Error> {
        let (chat, text, user) = (
            msg.chat_id.clone(),
            msg.text.clone(),
            Some(msg.user_id.clone()),
        );
        // The escape hatch first: a cancel must work in every active state.
        let this = self.rc();
        let args = (chat.clone(), text.clone(), user.clone());
        if start(async move {
            this.try_handle_cancel(&args.0, &args.1, args.2.as_deref())
                .await
        })
        .await?
        {
            return Ok(true);
        }
        let this = self.rc();
        let args = (chat.clone(), text.clone(), user.clone());
        if start(async move {
            this.try_handle_approval(&args.0, &args.1, args.2.as_deref())
                .await
        })
        .await?
        {
            return Ok(true);
        }
        let this = self.rc();
        let args = (chat.clone(), text.clone(), user.clone());
        if start(async move {
            this.try_handle_amendment(&args.0, &args.1, args.2.as_deref())
                .await
        })
        .await?
        {
            return Ok(true);
        }
        let this = self.rc();
        let sentence = CommandCaller {
            chat_id: msg.chat_id.clone(),
            user_id: user.clone(),
            channel_type: Some(msg.channel_type.as_str().to_owned()),
        };
        if start(async move {
            this.try_handle_revive(&chat, &text, user.as_deref(), Some(sentence))
                .await
        })
        .await?
        {
            return Ok(true);
        }
        self.start_from_intent(msg).await
    }

    /// The rest of `tryHandleIncoming`: what the message asks a new campaign for.
    async fn start_from_intent(&self, msg: &IncomingMessage) -> Result<bool, Error> {
        let Some(intent) = detect_campaign_intent(msg)? else {
            return Ok(false);
        };
        let chat_id = msg.chat_id.as_str();
        if self.has_active_for_chat(chat_id)? {
            // A gate on a document the user named asks which design it is.
            let gate = self.find_awaiting_approval(chat_id)?;
            if let Some(gate) = gate.filter(|g| g.gdd_to_confirm == Some(true)) {
                let name = held_document_name(gate.gdd_path.as_deref());
                let line = joined(&[
                    "The gate on ".into(),
                    name,
                    format!(" is still open. {CONFIRM_GATE_REPLY}").into(),
                ]);
                self.tell(&Owned::new(gate), line).await;
                return Ok(true);
            }
            return Ok(false); // one build per chat
        }
        if self.has_active_here()? {
            self.tell_chat(
                chat_id,
                "A campaign is already building this project from another conversation — not starting a second one against the same repo.".into(),
            )
            .await;
            return Ok(true);
        }
        let ctx = CampaignContext {
            chat_id: msg.chat_id.clone(),
            channel_type: msg.channel_type.as_str().to_owned(),
            user_id: msg.user_id.clone(),
            conversation_id: msg.conversation_id.clone(),
        };
        match intent {
            CampaignIntent::Idea { idea_text } => {
                let campaign = self.start_from_idea(&ctx, &idea_text)?;
                self.tell(
                    &campaign,
                    "Game idea received — drafting the GDD first. I'll show it to you once for approval, then the build runs to delivery on its own.".into(),
                )
                .await;
            }
            CampaignIntent::GddAttachment {
                gdd_text,
                source_name,
                confirm,
                others,
            } => {
                // Persist the supplied design into the repo FIRST.
                let gdd_path = self.call_persist_supplied_gdd(
                    &gdd_text,
                    &source_name,
                    confirm.then_some(true),
                )?;
                if confirm {
                    let trimmed = trim_units(msg.text.units());
                    let request = if trimmed.is_empty() {
                        source_name.clone()
                    } else {
                        js(trimmed.to_vec())
                    };
                    let held =
                        self.hold_at_approval_gate(&ctx, &request, &gdd_text, gdd_path.as_deref())?;
                    let kept = held
                        .with(|c| c.gdd_path.clone())
                        .map_or_else(String::new, |p| format!(", kept as `{p}`"));
                    let others = others.unwrap_or_default();
                    let line = joined(&[
                        joined(&[
                            "GDD received (".into(),
                            source_name.clone(),
                            format!("){kept} — but the message did not plainly ask to build it, so I am asking first.").into(),
                        ]),
                        also_offered("attached", &others),
                        format!(" {CONFIRM_GATE_REPLY}").into(),
                    ]);
                    self.tell(&held, line).await;
                    return Ok(true);
                }
                let campaign = self.start_from_gdd(&ctx, &gdd_text, gdd_path.as_deref())?;
                self.tell(
                    &campaign,
                    joined(&[
                        "GDD received (".into(),
                        source_name.clone(),
                        ") — planning the milestone ladder, then the build starts.".into(),
                    ]),
                )
                .await;
            }
            CampaignIntent::GddFromDocs { path } => {
                let named = match &path {
                    Some(path) => Some(self.call_read_named_gdd(&path.to_string_lossy())?),
                    None => None,
                };
                let (campaign, source) = match named {
                    Some(NamedGdd::Refusal(refusal)) => {
                        self.tell_chat(chat_id, refusal).await;
                        return Ok(true);
                    }
                    Some(NamedGdd::Read { text, path, source }) => (
                        Some(self.start_from_gdd(&ctx, &text, Some(&path))?),
                        Some(source),
                    ),
                    None => (self.start_from_gdd_from_docs(&ctx, None)?, None),
                };
                let Some(campaign) = campaign else {
                    self.tell_chat(chat_id, NO_GDD.into()).await;
                    return Ok(true);
                };
                let gdd_path = campaign.with(|c| c.gdd_path.clone());
                let shown = gdd_path.clone().unwrap_or_else(|| "undefined".to_owned());
                let from = match source {
                    Some(source) if Some(&source) != gdd_path.as_ref() => {
                        let kept =
                            gdd_path.map_or_else(String::new, |p| format!(", kept as `{p}`"));
                        format!("the text of `{source}`{kept}")
                    }
                    _ => format!("`{shown}`"),
                };
                self.tell(
                    &campaign,
                    format!("Building from {from} — planning the milestone ladder, then the build starts.").into(),
                )
                .await;
            }
            CampaignIntent::GddToConfirm { path, others } => {
                // A refusal is the same as for a build that starts at once.
                let found = match &path {
                    Some(path) => match self.call_read_named_gdd(&path.to_string_lossy())? {
                        NamedGdd::Read { text, path, source } => Some(Found { text, path, source }),
                        NamedGdd::Refusal(refusal) => {
                            self.tell_chat(chat_id, refusal).await;
                            return Ok(true);
                        }
                    },
                    None => self.newest_gdd_in_docs()?,
                };
                let Some(found) = found else {
                    self.tell_chat(chat_id, NO_GDD.into()).await;
                    return Ok(true);
                };
                let campaign =
                    self.hold_at_approval_gate(&ctx, &msg.text, &found.text, Some(&found.path))?;
                let kept = campaign
                    .with(|c| c.gdd_path.clone())
                    .filter(|p| *p != found.source)
                    .map_or_else(String::new, |p| format!(", its text kept as `{p}`"));
                let newest = if path.is_none() {
                    " (the newest GDD under docs/)"
                } else {
                    ""
                };
                let line = joined(&[
                    format!(
                        "I would build the game from `{}`{newest}{kept} — but the message did not plainly point the build at it, so I am asking first.",
                        found.source
                    )
                    .into(),
                    also_offered("named", &others.unwrap_or_default()),
                    format!(" {CONFIRM_GATE_REPLY}").into(),
                ]);
                self.tell(&campaign, line).await;
            }
            CampaignIntent::GddUnreadable {
                source_name,
                reason,
            } => {
                self.tell_chat(
                    chat_id,
                    joined(&[
                        "I received `".into(),
                        source_name,
                        format!(
                            "`, but {reason}. I am not starting a build from it, \
nor from another design in its place — paste the design into the message, or send it as a TXT file or a PDF with selectable text."
                        )
                        .into(),
                    ]),
                )
                .await;
            }
        }
        Ok(true)
    }

    /// "amend gdd": the GDD as it is on disk NOW becomes the approved one, by hash. The
    /// campaign the drift parked, too.
    pub async fn try_handle_amendment(
        &self,
        chat_id: &str,
        text: &JsString,
        user_id: Option<&str>,
    ) -> Result<bool, Error> {
        if !says(&AMEND_GDD_RE, text)? {
            return Ok(false);
        }
        let active = self.find_active_for_chat(chat_id)?;
        let was_active = active.is_some();
        let campaign = match active {
            Some(active) => Some(active),
            None => self.find_latest_revivable(chat_id)?,
        };
        let Some(campaign) = campaign else {
            return Ok(false);
        };
        let campaign = Owned::new(campaign);
        if user_id.is_some_and(|user| !self.caller_owns(&campaign, chat_id, user)) {
            self.tell_chat(
                chat_id,
                "Only the person who started this campaign can amend its GDD.".into(),
            )
            .await;
            return Ok(true);
        }
        let id = campaign.with(|c| c.id.clone());
        let amended = self.call_amend_approved_gdd(&id)?;
        // A stopped campaign runs the amended document only when someone revives it.
        let stopped = !was_active && campaign.with(|c| c.auto_revive_at.is_none());
        let line: JsString = match amended {
            None => {
                let (to_confirm, path) =
                    campaign.with(|c| (c.gdd_to_confirm == Some(true), c.gdd_path.clone()));
                if to_confirm && self.is_idea_mode_before_approval(&campaign) {
                    joined(&[
                        capitalised(&held_document_name(path.as_deref())),
                        " is not confirmed as the design yet, so there is nothing to amend — confirm it at the gate (**evet/onay**) instead.".into(),
                    ])
                } else if self.is_idea_mode_before_approval(&campaign) {
                    "The GDD is still a draft nobody has approved, so there is nothing to amend — approve it at the gate (**evet/onay**) instead.".into()
                } else {
                    format!(
                        "The GDD could not be re-read from {}, so nothing was amended.",
                        path.as_deref().unwrap_or("its path")
                    )
                    .into()
                }
            }
            Some(amended) => {
                let units: Vec<u16> = amended.hash.encode_utf16().take(8).collect();
                let mut line = format!(
                    "GDD amendment acknowledged: the document on disk ({}) is now the approved one; the next delivery is judged against it.",
                    lossy(&units)
                );
                if stopped {
                    line.push_str(" Reply **kampanya devam** to run it.");
                }
                let mut line = JsString::from(line);
                if let Some(note) = amended.note.filter(|n| !n.is_empty()) {
                    line.push_str("\n");
                    line.push(&note);
                }
                line
            }
        };
        self.tell(&campaign, line).await;
        Ok(true)
    }

    /// The approval gate. `user_id` none is a programmatic answer, where the whole text is the
    /// decision.
    pub async fn try_handle_approval(
        &self,
        chat_id: &str,
        text: &JsString,
        user_id: Option<&str>,
    ) -> Result<bool, Error> {
        let Some(campaign) = self.find_awaiting_approval(chat_id)? else {
            return Ok(false);
        };
        let campaign = Owned::new(campaign);
        if user_id.is_some_and(|user| !self.caller_owns(&campaign, chat_id, user)) {
            return Ok(false);
        }
        let trimmed = trim_units(text.units()).to_vec();
        if APPROVE_RE.test(&trimmed)? {
            self.approve_gate(&campaign).await?;
            return Ok(true);
        }
        let revision_note = match user_id {
            None => Some(trimmed),
            Some(_) => REVISE_RE
                .exec(&trimmed)?
                .and_then(|m| m.group(&trimmed, 1).map(|g| trim_units(g).to_vec())),
        };
        let Some(revision_note) = revision_note.filter(|n| !n.is_empty()) else {
            return Ok(false);
        };
        // A DOCUMENT THE USER NAMED IS CONFIRMED, NEVER REDRAFTED.
        let (to_confirm, path) =
            campaign.with(|c| (c.gdd_to_confirm == Some(true), c.gdd_path.clone()));
        if to_confirm {
            let line = joined(&[
                "This gate only confirms ".into(),
                held_document_name(path.as_deref()),
                format!(
                    " as the design — I do not rewrite a document you named. {CONFIRM_GATE_REPLY}"
                )
                .into(),
            ]);
            self.tell(&campaign, line).await;
            return Ok(true);
        }
        // CLAIM THE GATE BEFORE YIELDING, on the revision path too.
        let max = self.max_draft_attempts;
        let attempts = campaign.with(|c| {
            c.draft_attempts += 1.0;
            if c.draft_attempts <= max {
                c.state = CampaignState::DraftingGdd;
            }
            c.draft_attempts
        });
        if attempts <= max {
            self.persist(&campaign, false)?;
        }
        if attempts > max {
            campaign.with(|c| {
                c.state = CampaignState::Cancelled;
                c.last_error = Some("approval gate exceeded revision budget".into());
            });
            self.persist(&campaign, false)?;
            self.tell(
                &campaign,
                format!(
                    "Campaign cancelled after {} GDD revision rounds. Start a new campaign when the direction is clearer.",
                    sb_js::number::number_to_string(max)
                )
                .into(),
            )
            .await;
            return Ok(true);
        }
        self.tell(
            &campaign,
            format!(
                "Revision noted (round {}/{}) — rewriting the GDD.",
                sb_js::number::number_to_string(attempts),
                sb_js::number::number_to_string(max)
            )
            .into(),
        )
        .await;
        self.submit_draft(&campaign, Some(&js(revision_note)))?;
        Ok(true)
    }

    /// The approval branch of `tryHandleApproval`.
    async fn approve_gate(&self, campaign: &CampaignCell) -> Result<(), Error> {
        // Claim the gate BEFORE yielding.
        let (path, held) = campaign.with(|c| {
            c.state = CampaignState::Planning;
            (c.gdd_path.clone(), c.gdd_text.clone())
        });
        // THE APPROVED DOCUMENT IS FROZEN HERE: the text on disk at the moment of approval.
        let approved = path
            .as_deref()
            .and_then(|path| read_gdd_file(&self.project_root, path))
            .or(held);
        let Some(approved) = approved else {
            // NOTHING TO APPROVE: the gate stays where it is.
            campaign.with(|c| c.state = CampaignState::AwaitingApproval);
            self.tell(
                campaign,
                format!(
                    "There is no GDD to approve — {} could not be read and no text was taken in. Supply the document first.",
                    path.as_deref().unwrap_or("no document path")
                )
                .into(),
            )
            .await;
            return Ok(());
        };
        campaign.with(|c| {
            c.gdd_sha256 = Some(sha256_of(&approved));
            c.gdd_text = Some(approved);
            c.gdd_revision = Some(c.gdd_revision.unwrap_or(0.0) + 1.0);
        });
        self.persist(campaign, false)?;
        // THE ONE HUMAN GATE OF A WHOLE CAMPAIGN, recorded as a decision.
        let commit = self.call_project_revision().await?;
        let input = campaign.with(|c| decision_record(c, commit));
        safe_record_project_history(self.project_history.borrow().as_ref(), &input)?;
        self.tell(
            campaign,
            "GDD approved — planning the milestone ladder, then the build starts. First stop after this is the delivery report.".into(),
        )
        .await;
        self.launch_detached(campaign.with(|c| c.id.clone()));
        Ok(())
    }

    /// "kampanya devam": revive the newest failed or cancelled campaign on this chat.
    /// `sentence` is the chat caller whose words these are.
    pub async fn try_handle_revive(
        &self,
        chat_id: &str,
        text: &JsString,
        user_id: Option<&str>,
        sentence: Option<CommandCaller>,
    ) -> Result<bool, Error> {
        if !says(&REVIVE_RE, text)? {
            return Ok(false);
        }
        let Some(campaign) = self.find_latest_revivable(chat_id)? else {
            return Ok(false);
        };
        let campaign = Owned::new(campaign);
        // `/campaign revive` said in words: one rule for both.
        let gate = self.command_gate.borrow().clone();
        if let (Some(sentence), Some(gate)) = (sentence, gate)
            && start(gate(
                sentence,
                TaskCommand::Campaign,
                vec!["revive".to_owned()],
            ))
            .await?
        {
            return Ok(true);
        }
        if user_id.is_some_and(|user| !self.caller_owns(&campaign, chat_id, user)) {
            self.tell_chat(
                chat_id,
                "Only the person who started this campaign can revive it.".into(),
            )
            .await;
            return Ok(true);
        }
        if self.has_active_for_chat(chat_id)? || self.has_active_here()? {
            self.tell_chat(
                chat_id,
                "A campaign is already active for this project — the failed one stays parked."
                    .into(),
            )
            .await;
            return Ok(true);
        }
        // A REVIVAL IS A NEW GENERATION.
        let (id, milestone) = campaign.with(|c| {
            c.stop_generation = Some(c.stop_generation.unwrap_or(0.0) + 1.0);
            c.stop_requested_at = None;
            let milestone = current_index(c).map(|i| c.milestones[i].spec.id.clone());
            (c.id.clone(), milestone)
        });
        let Some(milestone) = milestone else {
            campaign.with(|c| {
                c.last_error = None;
                c.auto_revive_at = None;
            });
            if self.is_idea_mode_before_approval(&campaign) {
                // Idea mode, nothing approved yet: the gate (or the draft) is the work.
                campaign.with(|c| {
                    c.draft_attempts = 0.0;
                    c.draft_task_id = None;
                });
                let (this, cell) = (self.rc(), campaign.clone());
                start(async move {
                    this.reenter_approval_gate(&cell, Some("Reviving the campaign"))
                        .await
                })
                .await?;
                return Ok(true);
            }
            // Failed before or during planning: replan from the GDD.
            campaign.with(|c| c.state = CampaignState::Planning);
            self.persist(&campaign, false)?;
            self.tell(
                &campaign,
                "Reviving the campaign — replanning the milestone ladder from the GDD.".into(),
            )
            .await;
            self.launch_detached(id);
            return Ok(true);
        };
        let (this, cell) = (self.rc(), campaign.clone());
        start(async move { this.revive_at_current_milestone(&cell, &milestone).await }).await?;
        Ok(true)
    }

    /// "kampanya iptal": the in-product way to stop an active campaign, or one parked for
    /// self-revival.
    pub async fn try_handle_cancel(
        &self,
        chat_id: &str,
        text: &JsString,
        user_id: Option<&str>,
    ) -> Result<bool, Error> {
        if !says(&CANCEL_RE, text)? {
            return Ok(false);
        }
        let campaign = match self.find_active_for_chat(chat_id)? {
            Some(active) => Some(active),
            None => self.find_parked_for_chat(chat_id)?,
        };
        let Some(campaign) = campaign else {
            self.tell_chat(
                chat_id,
                "There is no active campaign on this chat — nothing to cancel.".into(),
            )
            .await;
            return Ok(true);
        };
        let campaign = Owned::new(campaign);
        if user_id.is_some_and(|user| !self.caller_owns(&campaign, chat_id, user)) {
            self.tell_chat(
                chat_id,
                "Only the person who started this campaign can cancel it.".into(),
            )
            .await;
            return Ok(true);
        }
        // A NEW GENERATION: a handler still holding the old row is refused at `persist`.
        let id = campaign.with(|c| {
            c.stop_generation = Some(c.stop_generation.unwrap_or(0.0) + 1.0);
            if let Some(i) = current_index(c)
                && c.milestones[i].status != MilestoneStatus::Green
            {
                c.milestones[i].status = MilestoneStatus::Failed;
            }
            c.state = CampaignState::Cancelled;
            c.auto_revive_at = None;
            c.last_error = Some("NOT DELIVERED — cancelled on request".into());
            c.id.clone()
        });
        self.persist(&campaign, false)?;
        self.cancel_live_lineages(&campaign, "the campaign was cancelled", false)?;
        self.cancel_draft_task(&campaign);
        info(
            "Campaign cancelled on request",
            [("id", id.into()), ("chatId", chat_id.into())],
        );
        self.tell(
            &campaign,
            "🛑 Campaign cancelled — nothing more will be submitted. Reply **kampanya devam** to start it again.".into(),
        )
        .await;
        Ok(true)
    }

    /// `/campaign cancel`.
    pub async fn cancel_by_command(
        &self,
        chat_id: &str,
        user_id: Option<&str>,
    ) -> Result<bool, Error> {
        let (this, chat) = (self.rc(), chat_id.to_owned());
        let user = user_id.map(str::to_owned);
        start(async move {
            this.try_handle_cancel(&chat, &"campaign cancel".into(), user.as_deref())
                .await
        })
        .await
    }

    /// `/campaign revive`: the same path as the "kampanya devam" text.
    pub async fn revive_by_command(
        &self,
        chat_id: &str,
        user_id: Option<&str>,
    ) -> Result<bool, Error> {
        let (this, chat) = (self.rc(), chat_id.to_owned());
        let user = user_id.map(str::to_owned);
        start(async move {
            this.try_handle_revive(&chat, &"kampanya devam".into(), user.as_deref(), None)
                .await
        })
        .await
    }

    /// May this chat caller decide for the campaign?
    pub(crate) fn caller_owns(
        &self,
        campaign: &CampaignCell,
        chat_id: &str,
        user_id: &str,
    ) -> bool {
        let (id, owner, own_chat) =
            campaign.with(|c| (c.id.clone(), c.user_id.clone(), c.chat_id.clone()));
        let trimmed = |s: &str| lossy(trim_units(&s.encode_utf16().collect::<Vec<_>>()));
        let requester = trimmed(&owner);
        let caller = trimmed(user_id);
        let actor = InstanceActor {
            role: InstanceRole::Guest,
            profile_id: Some(if caller.is_empty() {
                chat_id.to_owned()
            } else {
                caller
            }),
            chat_id: Some(chat_id.to_owned()),
        };
        let resource = if requester.is_empty() {
            InstanceResource {
                chat_id: Some(own_chat),
                ..InstanceResource::default()
            }
        } else {
            InstanceResource {
                profile_id: Some(requester),
                ..InstanceResource::default()
            }
        };
        let instance = InstanceFacts {
            shared: true,
            owner_profile_id: None,
        };
        let decision = decide_instance_access(&AccessRequest {
            surface: InstanceSurface::TaskControl,
            actor: &actor,
            resource: Some(&resource),
            instance: &instance,
            what: Some(&id),
        });
        if !decision.allowed {
            info(
                "Campaign decision refused",
                [("id", id.into()), ("reason", decision.reason.into())],
            );
        }
        decision.allowed
    }

    /// `/campaign waive <rid|label|§section> <reason>`: take GDD rows out of judgement.
    /// Returns whether any row was waived; the chat is told either way.
    pub async fn waive_by_command(
        &self,
        chat_id: &str,
        user_id: &str,
        target: &JsString,
        reason: &JsString,
    ) -> Result<bool, Error> {
        let Some(campaign) = self.find_for_status(Some(chat_id))? else {
            self.tell_chat(
                chat_id,
                "There is no campaign on this project — nothing to waive.".into(),
            )
            .await;
            return Ok(false);
        };
        let campaign = Owned::new(campaign);
        if !self.caller_owns(&campaign, chat_id, user_id) {
            self.tell_chat(
                chat_id,
                "Only the person who started this campaign can waive its GDD rows.".into(),
            )
            .await;
            return Ok(false);
        }
        let why = js(trim_units(&WHITESPACE_RUN.sub(reason.units(), " ")?).to_vec());
        let target_trimmed = js(trim_units(target.units()).to_vec());
        if target_trimmed.is_empty() || why.is_empty() {
            self.tell_chat(
                chat_id,
                "A waiver names its rows and gives a reason: `/campaign waive <row id, label or §section> <reason>`.".into(),
            )
            .await;
            return Ok(false);
        }
        let (unreadable, has_ledger, id) = campaign.with(|c| {
            (
                c.requirements_unreadable == Some(true),
                c.requirements.is_some(),
                c.id.clone(),
            )
        });
        if unreadable || !has_ledger {
            let line = if unreadable {
                "The requirement ledger could not be read — nothing was waived.".to_owned()
            } else {
                format!(
                    "Campaign `{id}` has no requirement ledger yet — there is no GDD row to waive."
                )
            };
            self.tell_chat(chat_id, line.into()).await;
            return Ok(false);
        }
        let trimmed_user = trim_units(&user_id.encode_utf16().collect::<Vec<_>>()).to_vec();
        let by = if trimmed_user.is_empty() {
            chat_id.to_owned()
        } else {
            lossy(&trimmed_user)
        };
        let request = WaiverRequest {
            target: target.clone(),
            reason: why.clone(),
            user_id: by.clone(),
            at_ms: date_now(),
        };
        let outcome = campaign.with(|c| apply_waiver(&mut c.campaign, &request))?;
        if outcome.waived.is_empty() {
            let line = if outcome.untouched.is_empty() {
                joined(&[
                    "No GDD row matches ".into(),
                    target_trimmed,
                    " — name a row id, the GDD's own label (G-04) or a section (§7.4); `/campaign rows` lists them.".into(),
                ])
            } else {
                let refs: Vec<JsString> = outcome.untouched.iter().map(row_ref).collect();
                let verb = if outcome.untouched.len() == 1 {
                    "is"
                } else {
                    "are"
                };
                joined(&[
                    "Nothing to waive: ".into(),
                    js_join(&refs, ", "),
                    format!(" {verb} already waived or excluded.").into(),
                ])
            };
            self.tell_chat(chat_id, line).await;
            return Ok(false);
        }
        if !self.persist(&campaign, false)? {
            self.tell_chat(
                chat_id,
                "The waiver could not be saved (the campaign was changed meanwhile) — send it again."
                    .into(),
            )
            .await;
            return Ok(false);
        }
        let rows = outcome
            .waived
            .iter()
            .map(|r| r.rid.clone().into())
            .collect();
        info(
            "GDD rows waived by a person",
            [
                ("id", id.as_str().into()),
                ("by", by.into()),
                ("target", target_trimmed.into()),
                ("rows", Value::Array(rows)),
                ("dequeued", (outcome.dequeued as f64).into()),
            ],
        );
        let refs: Vec<JsString> = outcome.waived.iter().take(12).map(row_ref).collect();
        let mut listed = js_join(&refs, ", ");
        if outcome.waived.len() > 12 {
            listed.push_str(&format!(", …and {} more", outcome.waived.len() - 12));
        }
        let dropped = if outcome.dequeued > 0 {
            format!(
                "; {} queued coverage item(s) were dropped",
                outcome.dequeued
            )
        } else {
            String::new()
        };
        let text = joined(&[
            format!("🖐 Waived {} GDD row(s) (", outcome.waived.len()).into(),
            outcome.how.clone(),
            format!(") on `{id}` — \"").into(),
            why,
            "\": ".into(),
            listed,
            format!(
                ". They no longer hold a milestone or the delivery back{dropped}. The waiver is listed in `/campaign` and in the delivery report."
            )
            .into(),
        ]);
        self.tell_chat(chat_id, text.clone()).await;
        if campaign.with(|c| c.chat_id != chat_id) {
            self.tell(&campaign, text).await;
        }
        Ok(true)
    }
}

fn decision_record(
    c: &sb_acceptance::campaign::campaign_storage::StoredCampaign,
    commit: String,
) -> ProjectHistoryRecorderInput {
    let revision = c.gdd_revision.unwrap_or(0.0);
    let sha = c.gdd_sha256.clone().unwrap_or_default();
    let mut payload = Object::new();
    payload.insert("campaignId", c.id.as_str());
    payload.insert("decision", "approved");
    payload.insert("gate", "gdd-approval");
    if let Some(path) = c.gdd_path.as_deref().filter(|p| !p.is_empty()) {
        payload.insert("gddPath", path);
    }
    if !sha.is_empty() {
        payload.insert("gddSha256", sha.as_str());
    }
    payload.insert("gddRevision", revision);
    payload.insert("draftAttempts", c.draft_attempts);
    payload.insert("channelType", c.channel_type.as_str());
    let revision_text = sb_js::number::number_to_string(revision);
    ProjectHistoryRecorderInput {
        kind: "decision".to_owned(),
        summary: format!("GDD approved for {}", c.id).into(),
        owner: Some(ProjectHistoryRecorderOwner {
            user_id: Some(c.user_id.as_str().into()),
            profile_id: None,
            shared: false,
            shared_with: None,
        }),
        version: Some(ProjectHistoryVersion {
            campaign_revision: Some(format!("gdd-r{revision_text}").into()),
            commit_sha: Some(commit.into()),
        }),
        payload: Some(payload),
        project_id: None,
        dedupe_key: Some(format!("{}:gdd-approval:{revision_text}:{sha}", c.id).into()),
    }
}

#[async_trait::async_trait(?Send)]
impl CampaignControl for CampaignManager {
    fn follow_requester(&self, msg: IncomingMessage) -> Result<(), AppError> {
        CampaignManager::follow_requester(self, &msg);
        Ok(())
    }

    async fn try_handle_incoming(&self, msg: IncomingMessage) -> Result<bool, AppError> {
        CampaignManager::try_handle_incoming(self, &msg)
            .await
            .map_err(Error::into_app)
    }
}
