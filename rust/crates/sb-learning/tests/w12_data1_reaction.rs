//! `response-attribution.test.ts`, "a reaction on an older message ...": what the pipeline does
//! with the reactions, alpha and trust of the rules of each run.

#![allow(clippy::unwrap_used)]

mod lrn3_hooks_support;

use std::cell::RefCell;
use std::rc::Rc;

use lrn3_hooks_support::*;
use sb_contracts::core::event_bus::{LearningEvent, typed_event_bus};
use sb_contracts::learning::feedback::response_attribution::*;
use sb_contracts::learning::types::InstinctType;
use sb_learning::learning::feedback::response_attribution::*;
use sb_learning::learning::pipeline::learning_pipeline::{ConsiderInstinct, LearningPipeline};

const LESSONS: [(&str, &str); 2] = [
    (
        "error CS0246: The type or namespace name 'EnemyView' could not be found",
        "Add the missing using directive for the Game.Views namespace",
    ),
    (
        "error CS1002: ; expected at PlayerController.cs line 42",
        "Terminate the statement with a semicolon before rebuilding",
    ),
];

async fn learn(pipeline: &LearningPipeline, (trigger, action): (&str, &str)) -> String {
    let mut wanted = ConsiderInstinct::new(InstinctType::ErrorFix, trigger, action);
    wanted.tool_name = Some("dotnet_build".into());
    let learned = pipeline.consider_instinct_creation(wanted).await;
    learned.unwrap().unwrap().id
}

async fn apply_in_run(pipeline: &LearningPipeline, id: &str, run: &str) {
    let mut used = event("chan-1", Some(run), "dotnet_build", &[id]);
    used.output = "Build succeeded".into();
    handle(pipeline, used).await;
    settle(pipeline, "chan-1", true, Some(1.0), Some(run));
}

#[test]
fn a_reaction_on_an_older_message_credits_only_the_rules_of_its_own_run() {
    with_world(|w| async move {
        let bus = typed_event_bus::<LearningEvent>();
        let pipeline = pipeline_with(&w.storage, test_config(), Some(bus.clone()));
        let older = learn(&pipeline, LESSONS[0]).await;
        let newer = learn(&pipeline, LESSONS[1]).await;
        apply_in_run(&pipeline, &older, "run-1").await;
        apply_in_run(&pipeline, &newer, "run-2").await;

        let runs: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
        let seen = runs.clone();
        let port = create_response_feedback_port(
            pipeline.get_response_attributions(),
            "discord",
            Rc::new(move |reaction| {
                seen.borrow_mut().push(reaction.run_id.clone());
                bus.emit(&LearningEvent::FeedbackReaction(reaction));
            }),
        );
        for (message, id, run) in [("msg-1", &older, "run-1"), ("msg-2", &newer, "run-2")] {
            port.record_response(
                "chan-1",
                message,
                ResponseAttribution {
                    instinct_ids: vec![id.clone()],
                    warned_rules: Vec::new(),
                    run_id: Some(run.to_owned()),
                    requester_user_id: Some("u1".to_owned()),
                },
            );
        }
        let react = |message: &str| {
            let target = ReactionTarget {
                chat_id: "chan-1".to_owned(),
                message_ref: Some(message.to_owned()),
            };
            let reaction = ReactionType::ThumbsUp;
            port.react(reaction, target, Some("u1"), ReactionSource::Reaction)
        };
        let alpha = |id: &str| get(&w.storage, id).bayesian_alpha.unwrap();
        let trust = |id: &str| {
            let level = get(&w.storage, id).trust_level;
            level.map_or_else(|| "new".to_owned(), |l| l.as_str().to_owned())
        };
        let (older_before, newer_before) = (alpha(&older), alpha(&newer));

        assert!(react("msg-1"));
        assert!(alpha(&older) > older_before);
        assert_eq!(alpha(&newer), newer_before);
        assert_eq!(
            (trust(&older), trust(&newer)),
            ("suggest_only".into(), "new".into())
        );

        let older_after = alpha(&older);
        assert!(react("msg-2"));
        assert!(alpha(&newer) > newer_before);
        assert_eq!(alpha(&older), older_after);
        assert_eq!(trust(&newer), "suggest_only");
        assert_eq!(
            *runs.borrow(),
            [Some("run-1".to_owned()), Some("run-2".to_owned())]
        );
        pipeline.stop();
    });
}
