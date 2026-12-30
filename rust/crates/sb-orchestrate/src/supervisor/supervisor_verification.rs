//! `supervisor/supervisor-verification.ts`: one node's result reviewed by another provider.

use std::rc::Rc;

use sb_budget::agents::providers::billed_call::{
    AskedModel, OnUsage, ProviderCallBilling, RunBilling, billed_stream_or_chat_text,
};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, StreamOrChatMode};
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_contracts::supervisor::supervisor_types::{NodeResult, SupervisorContext};
use sb_goals::supervisor::supervisor_types::{Unanswered, Verdict, VerificationVerdict};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_js::jsre;
use sb_providers::agents::orchestrator_runtime_utils::record_bare_provider_outcome;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_identity::{
    canonicalize_provider_name, provider_record_key,
};
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::selection::model_chooser::{Allows, ChoiceRole};
use sb_providers::agents::providers::selection::model_selector::{
    PickedProviders, SubstitutionRequest, assignment_of, picked_provider,
};
use sb_providers::agents::providers::selection::model_verdicts::{
    note_node_verification, worker_of_run,
};
use sb_rt::{Task, start};
use sb_values::agents::leaked_reasoning::strip_leaked_reasoning;

use crate::supervisor::node_scope::supervisor_node_run_id;
use crate::supervisor::result_aggregator::is_report_only_rejection;
use crate::supervisor::text::{head, join, js, trimmed};

/// An execution candidate's name and model.
pub type Candidate = (String, Option<String>);

/// What the verifier asks of the provider manager.
pub trait VerifierProviders: PickedProviders {
    /// `None`: the manager has no `listExecutionCandidates`.
    fn list_execution_candidates(
        &self,
        identity_key: Option<&str>,
    ) -> Option<Result<Vec<Candidate>, AppError>>;
    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError>;
    /// `None`: the manager has no `getPrimaryProviderByName`.
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Option<Result<Option<Rc<dyn IAIProvider>>, AppError>>;
    /// May work be routed to this provider at all? `None`: the manager does not say.
    fn allows_provider(&self, name: &str) -> Option<bool>;
}

impl VerifierProviders for ProviderManager {
    fn list_execution_candidates(
        &self,
        identity_key: Option<&str>,
    ) -> Option<Result<Vec<Candidate>, AppError>> {
        Some(
            ProviderManager::list_execution_candidates(self, identity_key).map(|all| {
                all.into_iter()
                    .map(|c| (c.name, Some(c.default_model)))
                    .collect()
            }),
        )
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(ProviderManager::get_provider_by_name(self, name, model))
    }

    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Option<Result<Option<Rc<dyn IAIProvider>>, AppError>> {
        Some(Ok(ProviderManager::get_primary_provider_by_name(
            self, name, model,
        )))
    }

    fn allows_provider(&self, name: &str) -> Option<bool> {
        Some(ProviderManager::allows_provider(self, name))
    }
}

fn extract_issues(value: Option<&Value>) -> Option<Vec<JsString>> {
    let Some(Value::Array(entries)) = value else {
        return None;
    };
    let issues: Vec<JsString> = entries
        .iter()
        .filter_map(|entry| entry.as_str().map(trimmed))
        .filter(|entry| !entry.is_empty())
        .take(5)
        .collect();
    (!issues.is_empty()).then_some(issues)
}

fn verdict_of(
    verdict: Verdict,
    issues: Option<Vec<JsString>>,
    verifier_provider: &str,
) -> VerificationVerdict {
    VerificationVerdict {
        verdict,
        issues,
        verifier_provider: verifier_provider.to_owned(),
        independent: None,
        unanswered: None,
    }
}

fn unanswered(why: Unanswered, issue: JsString, verifier_provider: &str) -> VerificationVerdict {
    VerificationVerdict {
        unanswered: Some(why),
        ..verdict_of(Verdict::Skipped, Some(vec![issue]), verifier_provider)
    }
}

/// The verdict a JSON object in the reply gives, if it gives one.
fn parsed_verdict(text: &JsString, verifier_provider: &str) -> Option<VerificationVerdict> {
    let found = jsre::fixed(r"\{[\s\S]*\}", "").exec(text.units())?;
    let object = JsString::from_units(found.as_slice(text.units()).to_vec());
    let parsed = json::parse_js(&object).ok()?;
    let verdict = parsed.get("verdict").and_then(Value::as_str);
    let named = verdict
        .and_then(JsString::to_utf8)
        .and_then(|v| match v.as_str() {
            "approve" => Some(Verdict::Approve),
            "flag_issues" => Some(Verdict::FlagIssues),
            "reject" => Some(Verdict::Reject),
            _ => None,
        });
    if let Some(named) = named {
        return Some(verdict_of(
            named,
            extract_issues(parsed.get("issues")),
            verifier_provider,
        ));
    }
    let approved = parsed.get("approved").and_then(Value::as_bool)?;
    let reasoning = parsed
        .get("reasoning")
        .and_then(Value::as_str)
        .map(trimmed)
        .filter(|r| !r.is_empty());
    Some(verdict_of(
        if approved {
            Verdict::Approve
        } else {
            Verdict::Reject
        },
        reasoning.map(|r| vec![r]),
        verifier_provider,
    ))
}

pub fn parse_supervisor_verification_verdict(
    response_text: Option<&JsString>,
    verifier_provider: &str,
) -> VerificationVerdict {
    let text = response_text.map(trimmed).unwrap_or_default();
    // An empty reply reviewed nothing: it counts as not verified.
    if text.is_empty() {
        return unanswered(
            Unanswered::Empty,
            "Verifier returned an empty review.".into(),
            verifier_provider,
        );
    }

    // A terminated reasoning block is stripped so a verdict after it still parses; an
    // unterminated one, or one with nothing after it, is named for what it is.
    let stripped = strip_leaked_reasoning(Some(&text));
    if stripped.reasoning_only || stripped.text.is_empty() {
        let issue = if stripped.reasoning_only {
            js!(
                "Verifier produced no verdict: its reply was an unterminated reasoning block (",
                text.len(),
                " chars) cut off before any JSON — the token cap or a thinking model leaking its block (",
                verifier_provider.to_owned(),
                "). This node was not reviewed."
            )
        } else {
            js!(
                "Verifier produced no verdict: its reply was a reasoning block (",
                text.len(),
                " chars) with nothing after it (",
                verifier_provider.to_owned(),
                "). This node was not reviewed."
            )
        };
        return unanswered(Unanswered::ReasoningOnly, issue, verifier_provider);
    }

    if let Some(verdict) = parsed_verdict(&stripped.text, verifier_provider) {
        return verdict;
    }

    // A verifier that did not answer in the requested JSON did not render a verdict; its
    // prose is a flag, never a pass.
    verdict_of(
        Verdict::FlagIssues,
        Some(vec![js!(
            "Verifier returned prose, not a verdict: ",
            head(&stripped.text, 240)
        )]),
        verifier_provider,
    )
}

/// How much of the worker's output the verifier sees; when it cuts, the prompt says so.
pub const VERIFICATION_OUTPUT_CHARS: usize = 12_000;

pub fn build_verification_prompt(node: &NodeResult) -> JsString {
    let files: Vec<JsString> = node
        .artifacts
        .iter()
        .take(8)
        .map(|a| js!("- ", a.action.as_str(), ": ", a.path))
        .collect();
    let tool_errors: Vec<JsString> = node
        .tool_results
        .iter()
        .filter(|r| r.is_error == Some(true))
        .take(4)
        .map(|r| js!("- ", head(&r.content, 400)))
        .collect();
    let shown = if node.output.len() > VERIFICATION_OUTPUT_CHARS {
        js!(
            head(&node.output, VERIFICATION_OUTPUT_CHARS),
            "\n[… cut by the system at ",
            VERIFICATION_OUTPUT_CHARS,
            " of ",
            node.output.len(),
            " characters — judge what is shown; an unclosed block here is this cut, NOT the worker's incompleteness]"
        )
    } else {
        node.output.clone()
    };
    let parts = [
        "Review this supervisor worker result for obvious correctness, completeness, and safety issues.".into(),
        "Approve if the result looks internally consistent and ready to merge upward.".into(),
        "Reject only for clear defects or contradictions.".into(),
        "Respond with strict JSON: {\"verdict\":\"approve\"} or {\"verdict\":\"flag_issues\",\"issues\":[\"...\"]} or {\"verdict\":\"reject\",\"issues\":[\"...\"]}.".into(),
        js!("Node: ", node.node_id),
        js!("Original provider: ", node.provider),
        js!("Original model: ", node.model),
        "Worker output:".into(),
        shown,
        if files.is_empty() {
            "Touched files: none reported".into()
        } else {
            js!("Touched files:\n", join(&files, "\n"))
        },
        if tool_errors.is_empty() {
            JsString::new()
        } else {
            js!("Tool errors:\n", join(&tool_errors, "\n"))
        },
    ];
    let shown: Vec<JsString> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    join(&shown, "\n")
}

struct Reviewer {
    provider_name: String,
    model: Option<String>,
    provider: Rc<dyn IAIProvider>,
    /// A chosen model with today's reviewer behind it: the reply says which answered.
    chosen: bool,
}

fn choose_verification_provider(
    manager: &dyn VerifierProviders,
    health: &ProviderHealthRegistry,
    original_provider_name: &str,
    identity_key: &str,
    also_worked: Option<&str>,
) -> Result<Option<Reviewer>, AppError> {
    // Independence is judged by seat.
    let original = provider_record_key(original_provider_name);
    let other = also_worked.map_or_else(|| original.clone(), provider_record_key);
    // The reviewer is work too: what the operator's chain excludes is excluded here.
    let mut candidates = match manager.list_execution_candidates(Some(identity_key)) {
        Some(found) => found?,
        None => Vec::new(),
    };
    candidates.extend(
        PickedProviders::list_available(manager)?
            .into_iter()
            .map(|p| (p.name, p.default_model)),
    );
    let candidates: Vec<(String, Option<String>)> = candidates
        .into_iter()
        .filter(|(name, _)| manager.allows_provider(name) != Some(false))
        .collect();

    let mut seen: Vec<String> = Vec::new();
    for (name, default_model) in candidates {
        let canonical = canonicalize_provider_name(Some(&name)).unwrap_or(name);
        let seat = provider_record_key(&canonical);
        if canonical.is_empty() || seat == original || seat == other || seen.contains(&canonical) {
            continue;
        }
        seen.push(canonical.clone());
        // Credential-listed is not usable.
        if !health.is_available(&canonical) {
            continue;
        }
        // The bare provider, never a chain: a bare build that fails is a refusal.
        let model = default_model.as_deref();
        let provider = match manager.get_primary_provider_by_name(&canonical, model) {
            Some(built) => built?,
            None => manager.get_provider_by_name(&canonical, model)?,
        };
        if let Some(provider) = provider {
            return Ok(Some(Reviewer {
                provider_name: canonical,
                model: default_model,
                provider,
                chosen: false,
            }));
        }
    }
    Ok(None)
}

/// Another model for the review, today's reviewer behind it: only with a strong record over
/// all work, and never on the worker's seat.
fn chosen_reviewer(
    manager: &dyn VerifierProviders,
    reviewer: Reviewer,
    worker_seat: String,
) -> Result<Reviewer, AppError> {
    let allows: Allows = Rc::new(move |candidate| candidate.seat != worker_seat);
    let request = SubstitutionRequest {
        role: Some(ChoiceRole::Unmeasured),
        model: reviewer.model.clone().filter(|m| !m.is_empty()),
        held: Some(false),
        allows: Some(allows),
        ..SubstitutionRequest::new(
            WorkloadType::Review,
            provider_record_key(&reviewer.provider_name),
        )
    };
    let manager: &dyn PickedProviders = manager;
    Ok(match picked_provider(manager, &request, Some(&[]))? {
        Some((substitution, provider)) => Reviewer {
            provider_name: substitution.pick.seat,
            model: Some(substitution.pick.model),
            provider,
            chosen: true,
        },
        None => reviewer,
    })
}

/// The seat whose model did the node's work, and a second one that may have.
fn worker_seats(node: &NodeResult, context: &SupervisorContext) -> (String, Option<String>) {
    let run = run_of(node, context);
    match worker_of_run(&run) {
        Some(served) => (served.seat, None),
        None => (
            node.provider.clone(),
            assignment_of(&run).map(|a| a.baseline.seat),
        ),
    }
}

fn run_of(node: &NodeResult, context: &SupervisorContext) -> String {
    supervisor_node_run_id(
        context.envelope.task_run_id.as_deref(),
        &context.envelope.chat_id,
        &node.node_id,
    )
}

/// The run's usage sink, as billing calls it.
pub(crate) fn usage_sink(context: &SupervisorContext) -> Option<OnUsage> {
    let sink = context.envelope.on_usage.clone()?;
    Some(Rc::new(move |event| {
        let event: sb_contracts::tasks::types::TaskUsageEvent = event;
        sink(WorkerUsageEvent {
            provider: event.provider,
            model: event.model,
            input_tokens: event.input_tokens,
            output_tokens: event.output_tokens,
            cache_creation_input_tokens: event.cache_creation_input_tokens,
            cache_read_input_tokens: event.cache_read_input_tokens,
        });
        Ok(())
    }))
}

/// The verifier of a node's result. It returns a promise already made.
pub type NodeVerifier =
    Rc<dyn Fn(NodeResult, SupervisorContext) -> Task<Result<VerificationVerdict, AppError>>>;

struct Verifier {
    manager: Rc<dyn VerifierProviders>,
    health: ProviderHealthRegistry,
    streaming_enabled: Option<bool>,
}

impl Verifier {
    async fn verify(
        self: Rc<Self>,
        node: NodeResult,
        context: SupervisorContext,
    ) -> Result<VerificationVerdict, AppError> {
        let manager = self.manager.as_ref();
        let (worker, also) = worker_seats(&node, &context);
        let mut reviewer = choose_verification_provider(
            manager,
            &self.health,
            &worker,
            &context.envelope.chat_id,
            also.as_deref(),
        )?;
        if let Some(found) = reviewer.take() {
            reviewer = Some(chosen_reviewer(
                manager,
                found,
                provider_record_key(&worker),
            )?);
        }
        let mut independent = true;
        if reviewer.is_none() {
            // No other healthy provider: review with the worker's own, and say so.
            let own = canonicalize_provider_name(Some(&worker)).unwrap_or(worker);
            if !own.is_empty() && self.health.is_available(&own) {
                let provider = match manager.get_primary_provider_by_name(&own, None) {
                    Some(built) => built?,
                    None => manager.get_provider_by_name(&own, None)?,
                };
                if let Some(provider) = provider {
                    reviewer = Some(Reviewer {
                        provider_name: format!(
                            "{own} (same provider — no independent verifier was healthy)"
                        ),
                        model: None,
                        provider,
                        chosen: false,
                    });
                    independent = false;
                }
            }
        }
        let Some(reviewer) = reviewer else {
            let provider = canonicalize_provider_name(Some(&node.provider))
                .unwrap_or_else(|| node.provider.clone());
            return Ok(unanswered(
                Unanswered::NoHealthyVerifier,
                "verification_skipped: no HEALTHY cross-provider verifier (every other provider is in cooldown or unconfigured) — this node was NOT independently verified".into(),
                &provider,
            ));
        };

        // Reviewing its own seat's work, the verifier may be the only seat left.
        let is_single_provider = !independent;
        // Streamed: a slow reasoning model then reports activity and completes.
        let response = billed_stream_or_chat_text(
            reviewer.provider.clone(),
            ProviderCallBilling::Run(RunBilling {
                purpose: "supervisor-verification".to_owned(),
                on_usage: usage_sink(&context),
                served: Some(AskedModel {
                    provider: provider_record_key(&reviewer.provider_name),
                    model: reviewer.model.clone().filter(|m| !m.is_empty()),
                }),
            }),
            "You are a verification agent. Review another worker's result for obvious issues and reply with strict JSON only.".into(),
            build_verification_prompt(&node),
            None,
            Some(StreamOrChatMode {
                streaming: self.streaming_enabled,
            }),
        )
        .await;
        match response {
            Ok(response) => {
                record_bare_provider_outcome(
                    &self.health,
                    reviewer.provider.as_ref(),
                    Ok(&response),
                    is_single_provider,
                );
                let answered = reviewer
                    .chosen
                    .then(|| response.served_by.as_ref().map(|s| s.provider.clone()))
                    .flatten();
                let mut parsed = parse_supervisor_verification_verdict(
                    Some(&response.text),
                    answered.as_deref().unwrap_or(&reviewer.provider_name),
                );
                if !independent {
                    parsed.independent = Some(false);
                }
                Ok(parsed)
            }
            Err(error) => {
                // Nothing else records a bare verifier.
                record_bare_provider_outcome(
                    &self.health,
                    reviewer.provider.as_ref(),
                    Err(&error),
                    is_single_provider,
                );
                let mut verdict = unanswered(
                    Unanswered::Threw,
                    error.message.as_str().into(),
                    &reviewer.provider_name,
                );
                if !independent {
                    verdict.independent = Some(false);
                }
                Ok(verdict)
            }
        }
    }
}

/// `streaming_enabled`: `Some(false)` = review with `chat()`, never `chatStream()`.
pub fn create_supervisor_node_verifier(
    manager: Rc<dyn VerifierProviders>,
    health: ProviderHealthRegistry,
    streaming_enabled: Option<bool>,
) -> NodeVerifier {
    let verifier = Rc::new(Verifier {
        manager,
        health,
        streaming_enabled,
    });
    // A pass or a fail is a verdict on the model that did the node's work; a flag or no
    // answer is neither.
    Rc::new(move |node: NodeResult, context: SupervisorContext| {
        let verifier = verifier.clone();
        start(async move {
            let inner = start(verifier.verify(node.clone(), context.clone()));
            let verdict = inner.await?;
            let issues = verdict.issues.clone().unwrap_or_default();
            let failed =
                verdict.verdict == Verdict::Reject && !is_report_only_rejection(&node, &issues);
            if failed || verdict.verdict == Verdict::Approve {
                note_node_verification(&run_of(&node, &context), !failed);
            }
            Ok(verdict)
        })
    })
}
