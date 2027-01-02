//! `src/learning/intervention/learned-instinct-trust.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use lrn3_hooks_support::*;
use sb_contracts::core::event_bus::{
    FeedbackReactionEvent, FeedbackReactionType, FeedbackSource, LearningEvent, WarnedRule,
    typed_event_bus,
};
use sb_contracts::learning::types::{
    Instinct, InstinctStatus, InstinctType, InterventionTier, TrustLevel,
};
use sb_js::json::{self, Value};
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::intervention::intervention_types::InterventionAction;
use sb_learning::learning::pipeline::learning_pipeline::{ConsiderInstinct, LearningPipeline};
use sb_learning::learning::seeds::strada_core_seeds::{STRADA_SEEDS, seed_strada_conventions};
use sb_learning::learning::storage::learning_storage::{LearningStorage, TrustSignal};
use sb_rt::{Bus, date_now};

const ACTION: &str = "Add the missing using directive for the Game.Views namespace";
const APPROVE: FeedbackReactionType = FeedbackReactionType::ThumbsUp;
const REJECT: FeedbackReactionType = FeedbackReactionType::ThumbsDown;

struct Trust {
    storage: LearningStorage,
    bus: Bus<LearningEvent>,
    pipeline: LearningPipeline,
    engine: InterventionEngine,
    runs: Cell<u32>,
    /// The run the next reaction is about.
    last_run: RefCell<Option<String>>,
}

fn with_trust<F, Fut>(case: F)
where
    F: FnOnce(Rc<Trust>) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    with_world(|w| async move {
        let bus = typed_event_bus::<LearningEvent>();
        let trust = Rc::new(Trust {
            storage: w.storage.clone(),
            pipeline: pipeline_with(&w.storage, test_config(), Some(bus.clone())),
            bus,
            engine: InterventionEngine::new(w.storage.clone()),
            runs: Cell::new(0),
            last_run: RefCell::new(None),
        });
        case(trust.clone()).await;
        trust.pipeline.stop();
    });
}

impl Trust {
    async fn learn(&self) -> String {
        let mut wanted = ConsiderInstinct::new(
            InstinctType::ErrorFix,
            "error CS0246: The type or namespace name 'EnemyView' could not be found",
            ACTION,
        );
        wanted.tool_name = Some("dotnet_build".into());
        let learned = self.pipeline.consider_instinct_creation(wanted).await;
        learned.unwrap().unwrap().id
    }

    /// One run that applied the instinct and ended in a clean success.
    async fn apply_in_run(&self, id: &str, tool: &str) {
        let run = format!("run-{}", self.runs.replace(self.runs.get() + 1));
        let mut used = event("chat-1", Some(&run), tool, &[id]);
        used.input = input("project", "Game.csproj").into();
        used.output = "Build succeeded".into();
        handle(&self.pipeline, used).await;
        settle(&self.pipeline, "chat-1", true, Some(1.0), Some(&run));
        self.last_run.replace(Some(run));
    }

    async fn apply(&self, id: &str) {
        self.apply_in_run(id, "dotnet_build").await;
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        &self,
        kind: FeedbackReactionType,
        ids: &[&str],
        user: Option<&str>,
        requester: Option<&str>,
        run: Option<String>,
        channel: &str,
        warned: Option<Vec<WarnedRule>>,
    ) {
        self.bus
            .emit(&LearningEvent::FeedbackReaction(FeedbackReactionEvent {
                r#type: kind,
                instinct_ids: ids.iter().map(|s| (*s).to_owned()).collect(),
                user_id: user.map(str::to_owned),
                source: FeedbackSource::Reaction,
                channel: channel.to_owned(),
                timestamp: date_now(),
                run_id: run,
                requester_user_id: requester.map(str::to_owned),
                warned_rules: warned,
            }));
    }

    /// A reaction on the last run's response, from the one who asked for it.
    fn react(&self, kind: FeedbackReactionType, id: &str, user: Option<&str>) {
        self.react_for(kind, id, user, user);
    }

    fn react_for(
        &self,
        kind: FeedbackReactionType,
        id: &str,
        user: Option<&str>,
        requester: Option<&str>,
    ) {
        let run = self.last_run.borrow().clone();
        self.emit(kind, &[id], user, requester, run, "web", None);
    }

    fn react_on(
        &self,
        kind: FeedbackReactionType,
        run: &str,
        requester: &str,
        user: &str,
        ids: &[&str],
        warned: Option<(&str, &str)>,
    ) {
        let warned = warned.map(|(instinct_id, tool_name)| {
            vec![WarnedRule {
                instinct_id: instinct_id.to_owned(),
                tool_name: tool_name.to_owned(),
            }]
        });
        let run = Some(run.to_owned());
        self.emit(
            kind,
            ids,
            Some(user),
            Some(requester),
            run,
            "discord",
            warned,
        );
    }

    fn get(&self, id: &str) -> Instinct {
        get(&self.storage, id)
    }

    fn trust(&self, id: &str) -> String {
        let level = self.get(id).trust_level;
        level.map_or_else(|| "new".to_owned(), |l| l.as_str().to_owned())
    }

    fn log(&self, id: &str) -> Vec<(String, String, String, Option<String>)> {
        self.storage
            .get_intervention_logs(Some(id), None)
            .unwrap()
            .into_iter()
            .map(|l| {
                (
                    l.tool_name.to_string(),
                    l.tier.to_string(),
                    l.action_taken.to_string_lossy(),
                    l.user_id.map(|u| u.to_string()),
                )
            })
            .collect()
    }

    fn actions(&self, id: &str) -> Vec<String> {
        let mut actions: Vec<String> = self.log(id).into_iter().map(|l| l.2).collect();
        actions.sort();
        actions
    }
}

/// The logged trust changes of one instinct.
fn changes(id: &str) -> Vec<sb_js::json::Object> {
    sb_log::logger::logger()
        .unwrap()
        .ring_buffer()
        .into_iter()
        .filter(|e| e.message.to_string_lossy() == "Learned instinct trust level changed")
        .filter_map(|e| e.meta)
        .filter(|m| m.get("instinctId").and_then(Value::as_str) == Some(&id.into()))
        .collect()
}

mod learned_instinct_trust_follows_explicit_human_signals_only {
    use super::*;

    #[test]
    fn the_agents_own_successful_applications_alone_do_not_change_the_trust_level() {
        with_trust(|t| async move {
            let id = t.learn().await;
            for _ in 0..40 {
                t.apply(&id).await;
            }
            let instinct = t.get(&id);
            assert!(instinct.stats.times_applied >= 20.0);
            assert_eq!(instinct.status, InstinctStatus::Permanent);
            assert!(instinct.confidence > 0.8);
            let mut trusted = instinct.clone();
            trusted.trust_level = Some(TrustLevel::AutoEnabled);
            assert_eq!(
                t.engine.evaluate("dotnet_build", &[trusted]).action,
                InterventionAction::AutoApply
            );

            assert_eq!(t.trust(&id), "new");
            let result = t.engine.evaluate("dotnet_build", &[instinct]);
            let tiers: Vec<_> = result.matches.iter().map(|m| m.tier).collect();
            assert_eq!(tiers, [Some(InterventionTier::Passive)]);
            assert_eq!(result.action, InterventionAction::Enrich);
        });
    }

    #[test]
    fn human_approvals_promote_it_to_warn_enabled_and_never_beyond() {
        let dir = sb_replay::TempDir::new().unwrap();
        sb_log::logger::create_logger("info", &dir.join("test.log")).unwrap();
        with_trust(|t| async move {
            let id = t.learn().await;
            let user = Some("user-1");

            t.apply(&id).await;
            t.react(APPROVE, &id, user);
            assert_eq!(t.trust(&id), "suggest_only");
            t.apply(&id).await;
            t.react(APPROVE, &id, user);
            assert_eq!(t.trust(&id), "suggest_only");
            t.apply(&id).await;
            t.react(APPROVE, &id, user);
            assert_eq!(t.trust(&id), "warn_enabled");

            for _ in 0..30 {
                t.apply(&id).await;
                t.react(APPROVE, &id, user);
            }
            let instinct = t.get(&id);
            assert_eq!(instinct.status, InstinctStatus::Permanent);
            assert!(instinct.confidence > 0.8);
            assert_eq!(t.trust(&id), "warn_enabled");
            assert_eq!(
                t.engine.evaluate("dotnet_build", &[instinct]).action,
                InterventionAction::Warn
            );

            let changes = changes(&id);
            let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap().to_string_lossy();
            let moved: Vec<_> = changes
                .iter()
                .map(|m| (text(m.get("from")), text(m.get("to"))))
                .collect();
            let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
            assert_eq!(
                moved,
                [
                    pair("new", "suggest_only"),
                    pair("suggest_only", "warn_enabled")
                ]
            );
            assert_eq!(
                changes[1].get("approvals").and_then(Value::as_number),
                Some(3.0)
            );
            assert_eq!(
                changes[1].get("rejections").and_then(Value::as_number),
                Some(0.0)
            );
            for meta in changes {
                let logged = json::stringify(&Value::Object(meta)).unwrap();
                assert!(!logged.contains(ACTION));
            }
        });
    }

    #[test]
    fn one_persons_repeated_reaction_to_one_run_counts_once() {
        with_trust(|t| async move {
            let id = t.learn().await;
            let user = Some("user-1");
            t.apply(&id).await;
            for _ in 0..5 {
                t.react(APPROVE, &id, user);
            }
            assert_eq!(t.trust(&id), "suggest_only");

            t.react_for(APPROVE, &id, Some("user-2"), user);
            t.react_for(APPROVE, &id, Some("user-3"), user);
            assert_eq!(t.trust(&id), "suggest_only");
            t.apply(&id).await;
            t.react(APPROVE, &id, user);
            assert_eq!(t.trust(&id), "suggest_only");
            t.apply(&id).await;
            t.react(APPROVE, &id, user);
            assert_eq!(t.trust(&id), "warn_enabled");
        });
    }

    #[test]
    fn a_rejection_demotes_one_step_and_blocks_re_promotion_to_warn_while_it_is_recent() {
        with_trust(|t| async move {
            let id = t.learn().await;
            let user = Some("user-1");
            for _ in 0..3 {
                t.apply(&id).await;
                t.react(APPROVE, &id, user);
            }
            assert_eq!(t.trust(&id), "warn_enabled");

            t.apply(&id).await;
            t.react(REJECT, &id, user);
            assert_eq!(t.trust(&id), "suggest_only");

            for _ in 0..3 {
                t.apply(&id).await;
                t.react(APPROVE, &id, user);
            }
            assert_eq!(t.trust(&id), "suggest_only");

            t.apply(&id).await;
            t.react(REJECT, &id, user);
            assert_eq!(t.trust(&id), "new");
        });
    }

    #[test]
    fn a_reaction_nobody_can_be_named_for_or_on_a_rule_no_run_applied_changes_nothing() {
        with_trust(|t| async move {
            let id = t.learn().await;
            t.react(APPROVE, &id, Some("user-1"));
            assert_eq!(t.trust(&id), "new");

            t.apply(&id).await;
            t.react(APPROVE, &id, None);
            assert_eq!(t.trust(&id), "new");

            t.last_run
                .replace(Some("run-that-applied-something-else".into()));
            t.react(APPROVE, &id, Some("user-1"));
            assert_eq!(t.trust(&id), "new");
        });
    }
}

fn first_seed(storage: &LearningStorage) -> Instinct {
    seed_strada_conventions(storage).unwrap();
    storage
        .get_instinct_by_pattern(&STRADA_SEEDS[0].pattern.into(), Some("global"))
        .unwrap()
        .unwrap()
}

mod curated_seed_rules_keep_their_trust {
    use super::*;

    #[test]
    fn a_curated_seed_rule_can_still_warn_and_reactions_do_not_move_its_trust() {
        with_trust(|t| async move {
            let seed = first_seed(&t.storage);
            assert_eq!(
                t.engine
                    .evaluate("file_write", std::slice::from_ref(&seed))
                    .action,
                InterventionAction::Warn
            );

            t.apply_in_run(&seed.id, "file_write").await;
            assert!(credits(&t.storage, &seed.id).iter().any(|c| c.applied));
            t.react(REJECT, &seed.id, Some("user-1"));
            t.apply_in_run(&seed.id, "file_write").await;
            t.react(APPROVE, &seed.id, Some("user-2"));
            assert_eq!(t.get(&seed.id).trust_level, seed.trust_level);
        });
    }
}

mod trust_signals_follow_the_reacted_to_response {
    use super::*;

    #[test]
    fn a_late_reaction_on_an_older_response_counts_for_that_responses_run_not_the_latest() {
        with_trust(|t| async move {
            let id = t.learn().await;
            let mut answered = Vec::new();
            for _ in 0..3 {
                t.apply(&id).await;
                answered.push(t.last_run.borrow().clone().unwrap());
            }
            for run in answered {
                t.react_on(APPROVE, &run, "user-1", "user-1", &[&id], None);
            }
            assert_eq!(t.trust(&id), "warn_enabled");
        });
    }

    #[test]
    fn a_non_requesters_reaction_changes_confidence_but_not_trust() {
        with_trust(|t| async move {
            let id = t.learn().await;
            t.apply(&id).await;
            let run = t.last_run.borrow().clone().unwrap();
            let before = t.get(&id).bayesian_alpha.unwrap();

            t.react_on(APPROVE, &run, "user-1", "user-2", &[&id], None);
            assert!(t.get(&id).bayesian_alpha.unwrap() > before);
            assert_eq!(t.trust(&id), "new");

            t.react_on(APPROVE, &run, "user-1", "user-1", &[&id], None);
            assert_eq!(t.trust(&id), "suggest_only");
        });
    }

    #[test]
    fn the_requesters_thumbs_down_on_a_warned_response_logs_dismissed_and_demotes_thumbs_up_is_logged_accepted()
     {
        with_trust(|t| async move {
            let id = t.learn().await;
            t.storage
                .update_instinct_trust_level(&id, &TrustLevel::WarnEnabled)
                .unwrap();
            let warned = Some((id.as_str(), "dotnet_build"));

            t.react_on(REJECT, "run-w1", "user-1", "user-2", &[], warned);
            assert!(t.log(&id).is_empty());
            assert_eq!(t.trust(&id), "warn_enabled");

            t.react_on(REJECT, "run-w1", "user-1", "user-1", &[], warned);
            t.react_on(REJECT, "run-w1", "user-1", "user-1", &[], warned);
            assert_eq!(
                t.log(&id),
                [(
                    "dotnet_build".to_owned(),
                    "warn".to_owned(),
                    "dismissed".to_owned(),
                    Some("user-1".to_owned())
                )]
            );
            assert_eq!(t.trust(&id), "suggest_only");

            t.react_on(APPROVE, "run-w2", "user-1", "user-1", &[], warned);
            assert_eq!(t.actions(&id), ["accepted", "dismissed"]);
            assert_eq!(
                t.storage.get_trust_signals(&id, 10.0).unwrap(),
                [TrustSignal::Approval, TrustSignal::Rejection]
            );
        });
    }

    #[test]
    fn accepted_warnings_never_promote_a_learned_rule_past_warn_enabled_and_a_seeds_verdict_leaves_its_trust()
     {
        with_trust(|t| async move {
            let id = t.learn().await;
            t.storage
                .update_instinct_trust_level(&id, &TrustLevel::WarnEnabled)
                .unwrap();
            for run in 0..12 {
                let warned = Some((id.as_str(), "dotnet_build"));
                t.react_on(
                    APPROVE,
                    &format!("run-a{run}"),
                    "user-1",
                    "user-1",
                    &[],
                    warned,
                );
            }
            assert_eq!(t.trust(&id), "warn_enabled");

            let seed = first_seed(&t.storage);
            let warned = Some((seed.id.as_str(), "file_write"));
            t.react_on(REJECT, "run-s1", "user-1", "user-1", &[], warned);
            assert_eq!(t.actions(&seed.id), ["dismissed"]);
            assert_eq!(t.get(&seed.id).trust_level, seed.trust_level);
        });
    }
}
