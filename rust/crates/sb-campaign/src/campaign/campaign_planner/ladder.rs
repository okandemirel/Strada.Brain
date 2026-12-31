//! The planner itself: the ladder in one reply, in stages when that fails, and the briefs a
//! document too large to plan from whole goes through.

use std::rc::Rc;

use sb_acceptance::campaign::gdd_scope::{GddScope, measure_gdd_scope, uncovered_sections};
use sb_acceptance::campaign::types::{MilestoneLadder, PlannedLadder, parse_milestone_ladder};
use sb_budget::agents::providers::billed_call::{ProviderCallBilling, billed_stream_or_chat_text};
use sb_budget::campaign::campaign_billing::{campaign_billing, planning_billing};
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, ProviderCallOptions, StreamOrChatMode,
};
use sb_js::json::{Object, Value, parse_js};
use sb_js::{JsError, JsString, len16, trim_units};
use sb_log::{Meta, get_logger_safe};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_outage::all_providers_cooling_down_ms;
use sb_rt::{Task, start, yield_now};
use sb_values::agents::leaked_reasoning::strip_leaked_reasoning;
use sb_values::campaign::campaign_planner::{balanced_json_objects, structural_outline};

use super::gdd_coverage::looks_like_json_echo;
use super::gdd_window::{GDD_FULL_CHARS, split_gdd_sections, window_gdd};
use super::prompts::{BRIEF_SYSTEM, planner_system};
use crate::Error;
use crate::re::{Rx, js_regex};
use crate::units::{js, sl, units};

/// Output budget for a ladder reply.
const PLAN_OUTPUT_TOKENS: f64 = 8000.0;
/// One stage of the staged plan: a short answer by construction.
const STAGE_OUTPUT_TOKENS: f64 = 2500.0;
/// The schema's own ceiling for a sprint instruction.
const PROMPT_CAP: usize = 8000;
/// What arms the visual gate, appended when the model did not ask for it.
const CAPTURE_DEMAND: &str = concat!(
    "\n\nFinish by CAPTURING A FRAME of what this sprint built (unity_capture_frame) and name the captured file in your report — a sprint that shows nothing is not done. ",
    "The frame must land under Recordings/ (that is where the delivery gate reads it from); a picture written anywhere else is not evidence this system can see.",
);

js_regex!(
    VISUAL_PROOF_RE,
    r"\b(?:captur(?:e|ed|ing)\s+(?:a\s+)?(?:frame|screenshot|image|still)|screenshot|captured\s+frame|prerender(?:ed)?\s+frame|unity_capture_frame|unity_prerender_frames)\b",
    "i"
);
js_regex!(QUOTE_RE, "\"", "g");
js_regex!(TITLE_NUMBER_RE, r"^\s*[\d.]+\s*", "");

/// The text the planner plans from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanningText {
    pub text: JsString,
    pub briefed: bool,
    pub sections: usize,
    pub failed: usize,
}

#[derive(Clone, Debug)]
struct Titled {
    title: JsString,
    covered_sections: Vec<JsString>,
}

#[derive(Clone)]
pub struct CampaignPlanner {
    provider: Option<Rc<dyn IAIProvider>>,
    /// STREAMING_ENABLED: `Some(false)` plans with `chat()`.
    streaming_enabled: Option<bool>,
    health: ProviderHealthRegistry,
}

#[cfg(any(test, feature = "test-hooks"))]
impl CampaignPlanner {
    pub fn wired_provider(&self) -> Option<Rc<dyn IAIProvider>> {
        self.provider.clone()
    }

    pub fn wired_streaming(&self) -> Option<bool> {
        self.streaming_enabled
    }
}

fn message_of(err: &Error) -> String {
    err.to_string()
}

fn error_meta(err: &Error) -> Meta {
    let mut meta = Meta::new();
    meta.insert("error", message_of(err));
    meta
}

fn js_text(value: &[u16]) -> Value {
    Value::String(js(value.to_vec()))
}

fn strings(all: &[JsString]) -> Value {
    Value::Array(all.iter().cloned().map(Value::String).collect())
}

fn quoted_list(all: &[JsString]) -> JsString {
    let mut out = JsString::new();
    for (i, item) in all.iter().enumerate() {
        out.push_str(if i == 0 { "\"" } else { ", \"" });
        out.push(item);
        out.push_str("\"");
    }
    out
}

fn claimed(ladder: &MilestoneLadder) -> Vec<JsString> {
    ladder
        .milestones
        .iter()
        .flat_map(|m| m.covered_sections.iter().cloned())
        .collect()
}

fn planned(ladder: MilestoneLadder, uncovered: Vec<JsString>, scope: &GddScope) -> PlannedLadder {
    PlannedLadder {
        ladder,
        uncovered_sections: uncovered,
        total_sections: scope.headings.len() as f64,
        min_milestones: scope.min_milestones,
        max_milestones: scope.max_milestones,
    }
}

impl CampaignPlanner {
    #[must_use]
    pub fn new(
        provider: Option<Rc<dyn IAIProvider>>,
        streaming_enabled: Option<bool>,
        health: ProviderHealthRegistry,
    ) -> Self {
        Self {
            provider,
            streaming_enabled,
            health,
        }
    }

    pub(super) fn provider(&self) -> Option<Rc<dyn IAIProvider>> {
        self.provider.clone()
    }

    /// Every planning call goes through here, so STREAMING_ENABLED governs them all. The call is
    /// made at once.
    pub(super) fn ask(
        &self,
        provider: Rc<dyn IAIProvider>,
        system_prompt: &str,
        user_message: &JsString,
        options: Option<ProviderCallOptions>,
    ) -> Task<Result<ProviderResponse, AppError>> {
        billed_stream_or_chat_text(
            provider,
            ProviderCallBilling::Ownerless(campaign_billing(planning_billing())),
            JsString::from(system_prompt),
            user_message.clone(),
            options,
            Some(StreamOrChatMode {
                streaming: self.streaming_enabled,
            }),
        )
    }

    /// Build the milestone ladder for a campaign.
    ///
    /// # Errors
    ///
    /// No provider, a provider outage or structurally invalid output: a campaign that cannot
    /// plan must not silently degrade into one giant sprint.
    pub async fn plan_milestones(
        &self,
        gdd_text: &JsString,
        gdd_path: Option<&JsString>,
        style_note: Option<&JsString>,
        scope_gate: Option<ScopeGateMode>,
    ) -> Result<PlannedLadder, Error> {
        if self.provider.is_none() {
            return Err(Error::new("campaign planning requires an LLM provider"));
        }
        let scope = measure_gdd_scope(gdd_text.clone())?;
        let system = planner_system(&scope, gdd_path.is_some(), scope_gate.unwrap_or_default());
        let planning = {
            let (this, gdd_text) = (self.clone(), gdd_text.clone());
            start(async move { this.gdd_for_planning(&gdd_text).await }).await?
        };

        // No file, no path.
        let mut user_message = JsString::new();
        match gdd_path {
            Some(path) => {
                user_message.push_str("GDD project-relative path: ");
                user_message.push(path);
            }
            None => user_message.push_str("GDD project-relative path: none — this design is not saved in the project, so each sprint prompt must restate what it needs from it"),
        }
        user_message.push_str("\n\n");
        if let Some(note) = style_note.filter(|n| !n.is_empty()) {
            user_message
                .push_str("Derived style profile (stored at style.json — generators read it): ");
            user_message.push(note);
            user_message.push_str("\n\n");
        }
        if planning.briefed {
            user_message.push_str(&format!(
                "<gdd-briefs sections=\"{}\" original-chars=\"{}\">\n",
                planning.sections,
                gdd_text.len()
            ));
            user_message.push(&planning.text);
            user_message.push_str("\n</gdd-briefs>\n\n");
        } else {
            user_message.push_str("<gdd>\n");
            user_message.push(&planning.text);
            user_message.push_str("\n</gdd>\n\n");
        }
        user_message.push_str("Produce the milestone ladder for this game.");

        // One retry, and the second ask names what was wrong with the first reply.
        let mut last_error: Option<Error> = None;
        for round in 0..2 {
            let ask = match &last_error {
                Some(err) if round > 0 => {
                    let mut ask = user_message.clone();
                    ask.push_str(&format!(
                        "\n\nYour previous reply could not be used: {}. Do NOT think out loud and do NOT restate the GDD: the FIRST character of your reply must be \"{{\" and the last must be \"}}\". No prose, no explanation, no markdown fence, no <reasoning> block.",
                        message_of(err)
                    ));
                    ask
                }
                _ => user_message.clone(),
            };
            match self.plan_round(&system, &ask, &user_message, &scope).await {
                Ok(ladder) => return Ok(ladder),
                Err(err) => {
                    let mut meta = Meta::new();
                    meta.insert("round", Value::Number(f64::from(round + 1)));
                    meta.insert("error", message_of(&err));
                    let _ = get_logger_safe().warn("Campaign planning round failed", Some(meta));
                    last_error = Some(err);
                    // A second round into a fully-cooling chain is a guaranteed burn.
                    yield_now().await;
                    if all_providers_cooling_down_ms(&self.health) > 0.0 {
                        break;
                    }
                }
            }
        }
        // Two short answers instead of one long one.
        let staged = {
            let this = self.clone();
            let (system, user_message, scope) =
                (system.clone(), user_message.clone(), scope.clone());
            start(async move { this.plan_in_stages(&system, &user_message, &scope).await })
        };
        // What throws while the staged ladder is measured is caught with the staging itself.
        let staged = match staged.await {
            Ok(staged) => uncovered_sections(&scope.headings, &claimed(&staged))
                .map(|uncovered| (staged, uncovered))
                .map_err(Error::from),
            Err(err) => Err(err),
        };
        match staged {
            Ok((staged, uncovered)) => {
                let mut meta = Meta::new();
                meta.insert("milestones", Value::Number(staged.milestones.len() as f64));
                meta.insert(
                    "cause",
                    last_error.as_ref().map(message_of).unwrap_or_default(),
                );
                let _ = get_logger_safe().warn(
                    "Campaign ladder planned in stages after the single-reply plan failed",
                    Some(meta),
                );
                return Ok(planned(staged, uncovered, &scope));
            }
            Err(err) => {
                let _ =
                    get_logger_safe().warn("Staged planning failed too", Some(error_meta(&err)));
            }
        }
        // Both rounds failed, or the first did and the chain is cooling: there is an error.
        Err(last_error.unwrap_or_else(|| Error::new("undefined")))
    }

    /// One round of the single-reply plan, with its one ask for the sections nobody claimed.
    async fn plan_round(
        &self,
        system: &str,
        ask: &JsString,
        user_message: &JsString,
        scope: &GddScope,
    ) -> Result<PlannedLadder, Error> {
        let mut ladder = self.started_plan_once(system, ask).await?;
        let mut uncovered = uncovered_sections(&scope.headings, &claimed(&ladder))?;
        if !uncovered.is_empty() {
            // Once: name the sections nobody claimed. What is still unclaimed is recorded.
            let mut meta = Meta::new();
            meta.insert(
                "uncovered",
                strings(uncovered.get(..uncovered.len().min(12)).unwrap_or_default()),
            );
            let _ = get_logger_safe().info(
                "Campaign plan leaves GDD sections unclaimed — asking once more",
                Some(meta),
            );
            let mut again = user_message.clone();
            again
                .push_str("\n\nYour previous ladder claimed no milestone for these GDD sections: ");
            again.push(&quoted_list(&uncovered));
            again.push_str(". Return the ladder again with every one of them covered by some milestone's coveredSections (add or extend milestones), or listed in \"excluded\" with the GDD's own reason.");
            let second: Result<(), Error> = async {
                let again = self.started_plan_once(system, &again).await?;
                let again_uncovered = uncovered_sections(&scope.headings, &claimed(&again))?;
                if again_uncovered.len() <= uncovered.len() {
                    ladder = again;
                    uncovered = again_uncovered;
                }
                Ok(())
            }
            .await;
            if let Err(err) = second {
                let _ = get_logger_safe().warn(
                    "Second planning round failed — keeping the first ladder",
                    Some(error_meta(&err)),
                );
            }
        }
        Ok(planned(ladder, uncovered, scope))
    }

    /// The ladder in two kinds of short reply: the titles and their sections first, then one
    /// prompt per milestone.
    async fn plan_in_stages(
        &self,
        system: &str,
        user_message: &JsString,
        scope: &GddScope,
    ) -> Result<MilestoneLadder, Error> {
        let Some(provider) = self.provider() else {
            return Err(Error::new("campaign planning requires an LLM provider"));
        };
        // The headings, not the document.
        let mut titles_ask = JsString::from(
            "These are the section headings of the game's design document, in order:\n",
        );
        for (i, h) in scope.headings.iter().enumerate() {
            if i > 0 {
                titles_ask.push_str("\n");
            }
            titles_ask.push_str(&format!("{}. ", i + 1));
            titles_ask.push(h);
        }
        titles_ask.push_str(&format!(
            "\n\nGroup them into between {} and {} build milestones, in order, each covering consecutive headings. Reply with this JSON and NOTHING else — no prose, no <reasoning>, no fence:\n{{\"milestones\":[{{\"title\":\"…\",\"coveredSections\":[\"…\"]}}]}}",
            sb_js::number::number_to_string(scope.min_milestones),
            sb_js::number::number_to_string(scope.max_milestones),
        ));
        let stage = ProviderCallOptions {
            max_tokens: Some(STAGE_OUTPUT_TOKENS),
            ..ProviderCallOptions::default()
        };
        let reply = self
            .ask(provider.clone(), system, &titles_ask, Some(stage.clone()))
            .await?;
        let mut titles = read_staged_titles(&reply.text)?;
        if titles.len() < 2 {
            // The document's own shape.
            titles = group_headings_into_milestones(scope)?
                .into_iter()
                .map(|(title, covered_sections)| Titled {
                    title,
                    covered_sections,
                })
                .collect();
            let mut meta = Meta::new();
            meta.insert("milestones", Value::Number(titles.len() as f64));
            let _ = get_logger_safe().warn(
                "Staged planning grouped the GDD's headings itself — the model returned no titles",
                Some(meta),
            );
        }
        if titles.len() < 2 {
            return Err(Error::new("staged planning: no milestone titles"));
        }

        let mut milestones = Vec::new();
        let total = titles.len();
        for (index, item) in titles.into_iter().enumerate() {
            let mut prompt_ask = user_message.clone();
            prompt_ask.push_str(&format!(
                "\n\nThis is step two, milestone {} of {total}: \"",
                index + 1
            ));
            prompt_ask.push(&item.title);
            prompt_ask.push_str("\"");
            if !item.covered_sections.is_empty() {
                prompt_ask.push_str(" covering ");
                prompt_ask.push(&quoted_list(&item.covered_sections));
            }
            prompt_ask.push_str(concat!(
                ".\n",
                "Write the sprint instruction for THIS milestone only: what to build, in this project, with what proof. ",
                "End it by demanding a CAPTURED FRAME of what was built, so the visual gate can run. ",
                "Reply with the instruction text itself — no JSON, no title, no preamble.",
            ));
            let reply = self
                .ask(provider.clone(), system, &prompt_ask, Some(stage.clone()))
                .await?;
            // Room for the demand.
            let stripped = strip_leaked_reasoning(Some(&reply.text)).text;
            let prompt = sl(
                trim_units(stripped.units()),
                0,
                PROMPT_CAP - len16(CAPTURE_DEMAND) - 2,
            )
            .to_vec();
            // A milestone with no instruction is not a milestone.
            if prompt.len() < 40 {
                continue;
            }
            // An instruction is prose.
            if looks_like_json_echo(&prompt)? {
                let mut meta = Meta::new();
                meta.insert("milestone", item.title.slice(0, Some(80)));
                let _ = get_logger_safe().warn(
                    "Staged planning got JSON where a sprint instruction belongs — milestone dropped",
                    Some(meta),
                );
                continue;
            }
            // The visual gate is armed by the sprint's own instruction.
            let gated = if VISUAL_PROOF_RE.test(&prompt)? {
                prompt
            } else {
                let mut gated = trim_end_units(&prompt);
                gated.extend(units(CAPTURE_DEMAND));
                gated
            };
            let milestone: Object = [
                ("title", Value::String(item.title)),
                ("prompt", js_text(&gated)),
                ("coveredSections", strings(&item.covered_sections)),
                ("deliverables", Value::Array(Vec::new())),
            ]
            .into_iter()
            .collect();
            milestones.push(Value::Object(milestone));
        }
        let ladder: Object = [
            ("milestones", Value::Array(milestones)),
            ("excluded", Value::Array(Vec::new())),
        ]
        .into_iter()
        .collect();
        parse_milestone_ladder(Value::Object(ladder)).map_err(|issues| {
            Error::new(format!(
                "staged planning produced no usable ladder ({})",
                issues.prettify().slice(0, Some(200)).to_string_lossy()
            ))
        })
    }

    /// The text the planner plans from: the document itself when it fits, otherwise one model
    /// brief per section. A failed brief falls back to the section's structural outline.
    ///
    /// # Errors
    ///
    /// The `RangeError` of the section cutter.
    pub async fn gdd_for_planning(&self, gdd_text: &JsString) -> Result<PlanningText, Error> {
        let fits = gdd_text.len() <= GDD_FULL_CHARS;
        let provider = match self.provider() {
            Some(provider) if !fits => provider,
            _ => {
                return Ok(PlanningText {
                    text: if fits {
                        gdd_text.clone()
                    } else {
                        window_gdd(gdd_text, None)
                    },
                    briefed: false,
                    sections: 0,
                    failed: 0,
                });
            }
        };
        let chunks = split_gdd_sections(gdd_text, None, None)?;
        let mut briefs: Vec<JsString> = Vec::new();
        let mut failed = 0;
        for chunk in &chunks {
            let brief: Result<JsString, Error> = async {
                let heading = QUOTE_RE.sub(chunk.heading.units(), "'")?;
                let mut user = JsString::from("<section heading=\"");
                user.push(&js(heading));
                user.push_str("\">\n");
                user.push(&chunk.text);
                user.push_str("\n</section>");
                let response = self
                    .ask(provider.clone(), BRIEF_SYSTEM, &user, None)
                    .await?;
                let brief = strip_leaked_reasoning(Some(&response.text)).text;
                let brief = trim_units(brief.units());
                if brief.is_empty() {
                    return Err(Error::new("empty brief"));
                }
                Ok(js(sl(brief, 0, 6_000).to_vec()))
            }
            .await;
            match brief {
                Ok(brief) => briefs.push(brief),
                Err(err) => {
                    failed += 1;
                    let mut meta = Meta::new();
                    meta.insert("heading", chunk.heading.slice(0, Some(80)));
                    meta.insert("error", message_of(&err));
                    let _ = get_logger_safe().warn(
                        "GDD section brief failed — using its structural outline",
                        Some(meta),
                    );
                    let mut outline = chunk.heading.clone();
                    outline.push_str("\n[brief could not be made — structural outline follows]\n");
                    outline.push(&structural_outline(&chunk.text, None));
                    briefs.push(outline);
                }
            }
        }
        let mut meta = Meta::new();
        meta.insert("chars", Value::Number(gdd_text.len() as f64));
        meta.insert("sections", Value::Number(chunks.len() as f64));
        meta.insert("failed", Value::Number(f64::from(failed)));
        let _ = get_logger_safe().info("GDD briefed section by section for planning", Some(meta));
        let outline_only = if failed > 0 {
            format!(", {failed} represented by outline only (brief failed)")
        } else {
            String::new()
        };
        let mut text = JsString::from(
            format!(
                "[This GDD is {} characters — beyond the whole-document window — so it was briefed section by section: {} sections{outline_only}. Every section is below.]\n\n",
                gdd_text.len(),
                chunks.len()
            )
            .as_str(),
        );
        for (i, brief) in briefs.iter().enumerate() {
            if i > 0 {
                text.push_str("\n\n---\n\n");
            }
            text.push(brief);
        }
        Ok(PlanningText {
            text,
            briefed: true,
            sections: chunks.len(),
            failed: failed as usize,
        })
    }

    /// `this.planOnce(...)`, the call made at once.
    fn started_plan_once(
        &self,
        system: &str,
        user_message: &JsString,
    ) -> Task<Result<MilestoneLadder, Error>> {
        let (this, system, user_message) = (self.clone(), system.to_owned(), user_message.clone());
        start(async move { this.plan_once(&system, &user_message).await })
    }

    async fn plan_once(
        &self,
        system: &str,
        user_message: &JsString,
    ) -> Result<MilestoneLadder, Error> {
        let Some(provider) = self.provider() else {
            return Err(Error::new("campaign planning requires an LLM provider"));
        };
        // A ladder is a long answer.
        let options = ProviderCallOptions {
            max_tokens: Some(PLAN_OUTPUT_TOKENS),
            ..ProviderCallOptions::default()
        };
        let response = self
            .ask(provider, system, user_message, Some(options))
            .await?;
        let text = response.text;
        // Every balanced object, last first.
        let stripped = strip_leaked_reasoning(Some(&text));
        let candidates = balanced_json_objects(&stripped.text);
        if candidates.is_empty() {
            let mut meta = Meta::new();
            meta.insert("reply", text.slice(0, Some(400)));
            meta.insert("reasoningOnly", Value::Bool(stripped.reasoning_only));
            let _ =
                get_logger_safe().warn("Campaign planner reply carried no JSON object", Some(meta));
            return Err(Error::new(if stripped.reasoning_only {
                "campaign planner spent its whole reply thinking out loud and never reached the JSON"
            } else {
                "campaign planner returned no JSON object"
            }));
        }
        let mut last_issues = None;
        for candidate in candidates.iter().rev() {
            let Ok(parsed) = parse_js(candidate) else {
                continue;
            };
            match parse_milestone_ladder(parsed) {
                Ok(ladder) => return Ok(ladder),
                Err(issues) => last_issues = Some(issues.prettify().slice(0, Some(300))),
            }
        }
        if let Some(issues) = last_issues {
            let mut meta = Meta::new();
            meta.insert("issues", issues);
            let _ = get_logger_safe().warn("Campaign planner output failed validation", Some(meta));
            return Err(Error::new(
                "campaign planner output failed schema validation",
            ));
        }
        Err(Error::new("campaign planner returned malformed JSON"))
    }

    /// One plain call for a caller outside the planner, through the same call path. The reply's
    /// text with leaked thinking removed.
    ///
    /// # Errors
    ///
    /// No provider, and what the call throws.
    pub async fn complete(&self, system: &str, user: &JsString) -> Result<JsString, Error> {
        let Some(provider) = self.provider() else {
            return Err(Error::new("campaign planner has no LLM provider"));
        };
        let response = self.ask(provider, system, user, None).await?;
        Ok(strip_leaked_reasoning(Some(&response.text)).text)
    }
}

/// `trimEnd()`: the trim of the text behind one letter, less that letter.
fn trim_end_units(text: &[u16]) -> Vec<u16> {
    let mut held = units("x");
    held.extend_from_slice(text);
    let kept = trim_units(&held).len() - 1;
    sl(text, 0, kept).to_vec()
}

/// Titles and sections out of a step-one reply, however it was wrapped.
fn read_staged_titles(text: &JsString) -> Result<Vec<Titled>, JsError> {
    let stripped = strip_leaked_reasoning(Some(text)).text;
    for candidate in balanced_json_objects(&stripped).iter().rev() {
        let Ok(parsed) = parse_js(candidate) else {
            continue;
        };
        let rows = parsed
            .get("milestones")
            .and_then(Value::as_array)
            .unwrap_or_default();
        // Reading a property of `null` throws, and the next candidate is tried.
        if rows.iter().any(|r| matches!(r, Value::Null)) {
            continue;
        }
        let titles: Vec<Titled> = rows
            .iter()
            .map(|r| Titled {
                title: r
                    .get("title")
                    .and_then(Value::as_str)
                    .map_or_else(JsString::new, |t| {
                        js(sl(trim_units(t.units()), 0, 200).to_vec())
                    }),
                covered_sections: r
                    .get("coveredSections")
                    .and_then(Value::as_array)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|h| !h.is_empty())
                    .take(40)
                    .cloned()
                    .collect(),
            })
            .filter(|r| !r.title.is_empty())
            .take(24)
            .collect();
        if titles.len() >= 2 {
            return Ok(titles);
        }
    }
    Ok(Vec::new())
}

/// The GDD's own shape as a ladder: consecutive headings in equal groups, named by the first
/// heading of each group. Each is (title, covered sections).
///
/// # Errors
///
/// A pattern that runs out of V8's stack.
pub fn group_headings_into_milestones(
    scope: &GddScope,
) -> Result<Vec<(JsString, Vec<JsString>)>, JsError> {
    let headings: Vec<&JsString> = scope
        .headings
        .iter()
        .filter(|h| !trim_units(h.units()).is_empty())
        .collect();
    if headings.is_empty() {
        return Ok(Vec::new());
    }
    let target = f64::max(
        2.0,
        f64::min(
            scope.max_milestones,
            f64::max(scope.min_milestones, (headings.len() as f64 / 5.0).ceil()),
        ),
    );
    let per_group = (headings.len() as f64 / target).ceil() as usize;
    let mut out = Vec::new();
    for group in headings.chunks(per_group.max(1)) {
        let Some(first) = group.first() else {
            continue;
        };
        // "24. Photo Mode" → "Photo Mode".
        let named = TITLE_NUMBER_RE.sub(first.units(), "")?;
        let named = sl(&named, 0, 200);
        let title = if named.is_empty() {
            sl(first.units(), 0, 200)
        } else {
            named
        };
        out.push((
            js(title.to_vec()),
            group.iter().take(40).map(|h| (*h).clone()).collect(),
        ));
    }
    out.truncate(scope.max_milestones as usize);
    Ok(out)
}
