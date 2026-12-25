//! `src/learning/storage/user-scoped-instincts.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_contracts::learning::types::{
    CorrectionRecord, FeedbackSource, Instinct, InstinctStatus, ScopeFilterMode, ScopeType,
};
use sb_learning::learning::matching::pattern_matcher::SimilarOptions;
use sb_learning::learning::pipeline::learning_pipeline::*;
use sb_learning::learning::storage::learning_storage::{LearningStorage, ScopeQuery};

const PROJECT: &str = "/projects/widget-shop";
const SHADER_RULE: &str = "alice rule about shader compilation";

fn make(name: &str, trigger: &str, confidence: f64) -> Instinct {
    instinct(&format!(
        r#""name":"{name}","type":"user_teaching","triggerPattern":"{trigger}","confidence":{confidence}"#
    ))
}

fn setup(storage: &LearningStorage) -> LearningPipeline {
    let pipeline = pipeline_with(storage, test_config(), None);
    pipeline.set_project_path(PROJECT);
    pipeline
}

fn teach(storage: &LearningStorage, content: &str, kind: ScopeType, user: Option<&str>) -> String {
    let pipeline = setup(storage);
    let id = pipeline
        .teach_explicit(&content.into(), kind, user)
        .unwrap();
    pipeline.stop();
    id
}

fn query(
    storage: &LearningStorage,
    filter: ScopeFilterMode,
    user: Option<&str>,
    status: Option<Vec<InstinctStatus>>,
) -> Vec<Instinct> {
    let mut asked = ScopeQuery::new(PROJECT.to_owned(), filter);
    asked.user_id = user.map(str::to_owned);
    asked.status = status;
    storage.get_instincts_for_scope(&asked).unwrap()
}

fn ids(storage: &LearningStorage, filter: ScopeFilterMode, user: Option<&str>) -> Vec<String> {
    query(storage, filter, user, None)
        .into_iter()
        .map(|i| i.id)
        .collect()
}

mod user_scoped_learning_keeps_its_owner {
    use super::*;

    #[test]
    fn a_teaching_scoped_to_one_user_is_not_retrieved_in_another_users_scope() {
        with_world(|w| async move {
            let s = &w.storage;
            let taught = teach(
                s,
                "always prefix feature branches with alice/",
                ScopeType::User,
                Some("alice"),
            );
            let filter = ScopeFilterMode::ProjectAndUniversal;
            assert!(!ids(s, filter, Some("bob")).contains(&taught));
            assert!(ids(s, filter, Some("alice")).contains(&taught));
        });
    }

    #[test]
    fn neither_users_teaching_leaks_into_the_others_scope() {
        with_world(|w| async move {
            let s = &w.storage;
            let alices = teach(
                s,
                "alice prefers rebase over merge",
                ScopeType::User,
                Some("alice"),
            );
            let bobs = teach(
                s,
                "bob prefers squashing every branch",
                ScopeType::User,
                Some("bob"),
            );

            let alice = ids(s, ScopeFilterMode::All, Some("alice"));
            let bob = ids(s, ScopeFilterMode::All, Some("bob"));
            assert!(alice.contains(&alices) && !alice.contains(&bobs));
            assert!(bob.contains(&bobs) && !bob.contains(&alices));
        });
    }

    #[test]
    fn the_scope_type_and_owner_of_a_user_teaching_survive_the_read_path() {
        with_world(|w| async move {
            let taught = teach(
                &w.storage,
                "never edit generated assets",
                ScopeType::User,
                Some("alice"),
            );
            let read = get(&w.storage, &taught);
            assert_eq!(read.scope_type, Some(ScopeType::User));
            assert_eq!(read.user_id.as_deref(), Some("alice"));
        });
    }

    #[test]
    fn a_correction_records_the_user_who_made_it() {
        with_world(|w| async move {
            let pipeline = setup(&w.storage);
            pipeline
                .record_correction(CorrectionRecord {
                    original: "Task.Run(() => DoWork())".into(),
                    corrected: "UniTask.Run(() => DoWork()) in every MonoBehaviour".into(),
                    source: FeedbackSource::NaturalLanguage,
                    user_id: Some("alice".into()),
                    instinct_ids: None,
                })
                .await
                .unwrap();
            pipeline.stop();

            let status = Some(vec![
                InstinctStatus::Proposed,
                InstinctStatus::Active,
                InstinctStatus::Permanent,
            ]);
            let alice = query(
                &w.storage,
                ScopeFilterMode::All,
                Some("alice"),
                status.clone(),
            );
            let bob = query(&w.storage, ScopeFilterMode::All, Some("bob"), status);
            assert_eq!(alice.len(), 1);
            assert_eq!(alice[0].user_id.as_deref(), Some("alice"));
            assert!(bob.is_empty());
        });
    }

    #[test]
    fn merging_a_user_scoped_instinct_into_another_does_not_widen_it_to_the_whole_project() {
        with_world(|w| async move {
            let s = &w.storage;
            let loser = make("alice private", "some trigger pattern", 0.6);
            let winner = make("shared elsewhere", "some trigger pattern", 0.9);
            s.create_instinct(&loser, None).unwrap();
            s.create_instinct(&winner, None).unwrap();
            s.add_instinct_scope_v2(&loser.id, PROJECT, Some("user"), Some("alice"))
                .unwrap();
            s.add_instinct_scope_v2(&winner.id, "/projects/other", Some("project"), None)
                .unwrap();

            s.merge_instincts(&winner.id, &loser.id).unwrap();

            let transferred = s
                .get_instinct_scopes(&winner.id)
                .unwrap()
                .into_iter()
                .find(|scope| scope.project_path == PROJECT)
                .unwrap();
            assert_eq!(transferred.scope_type.as_deref(), Some("user"));
            assert_eq!(transferred.user_id.as_deref(), Some("alice"));
            assert!(!ids(s, ScopeFilterMode::ProjectOnly, Some("bob")).contains(&winner.id));
            assert!(ids(s, ScopeFilterMode::ProjectOnly, Some("alice")).contains(&winner.id));
        });
    }

    #[test]
    fn the_matchers_scope_context_carries_the_user_so_another_users_teaching_is_no_candidate() {
        with_world(|w| async move {
            let taught = teach(&w.storage, SHADER_RULE, ScopeType::User, Some("alice"));
            let matcher = matcher(&w.storage);
            for (user, sees) in [("bob", false), ("alice", true)] {
                let found = matcher
                    .find_similar_instincts(
                        SHADER_RULE.into(),
                        SimilarOptions {
                            scope: Some(scope(PROJECT, Some(user), 1.1)),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap();
                let held = found
                    .iter()
                    .any(|m| m.instinct.as_ref().is_some_and(|i| i.id == taught));
                assert_eq!(held, sees, "{user}");
            }
        });
    }

    #[test]
    fn the_retriever_asks_for_the_turns_user_so_the_owner_gets_their_own_teaching_back() {
        with_world(|w| async move {
            let taught = teach(&w.storage, SHADER_RULE, ScopeType::User, Some("alice"));
            let asked = scope(PROJECT, None, 1.1);
            let alice = retrieved(&w.storage, asked.clone(), SHADER_RULE, Some("alice")).await;
            assert!(alice.contains(&taught));
            let bob = retrieved(&w.storage, asked, SHADER_RULE, Some("bob")).await;
            assert!(!bob.contains(&taught));
        });
    }

    #[test]
    fn project_and_global_scoped_learning_stays_visible_to_every_user() {
        with_world(|w| async move {
            let s = &w.storage;
            let projects = teach(s, "this repo builds with pnpm", ScopeType::Project, None);
            let universal = make("universal rule", "universal trigger", 0.8);
            s.create_instinct(&universal, None).unwrap();
            s.add_instinct_scope_v2(&universal.id, "*", Some("global"), None)
                .unwrap();

            for user in [Some("alice"), Some("bob"), None] {
                let held = ids(s, ScopeFilterMode::ProjectAndUniversal, user);
                assert!(held.contains(&projects), "{user:?}");
                assert!(held.contains(&universal.id), "{user:?}");
            }
        });
    }

    #[test]
    fn a_user_scoped_row_with_no_recorded_owner_written_before_this_fix_reaches_nobody() {
        with_world(|w| async move {
            let s = &w.storage;
            let legacy = make("legacy user rule", "legacy trigger", 0.8);
            s.create_instinct(&legacy, None).unwrap();
            s.add_instinct_scope_v2(&legacy.id, PROJECT, Some("user"), None)
                .unwrap();
            for user in ["alice", "bob"] {
                let held = ids(s, ScopeFilterMode::ProjectOnly, Some(user));
                assert!(!held.contains(&legacy.id), "served to {user}");
            }
        });
    }

    #[test]
    fn an_unscoped_query_no_user_id_still_returns_the_projects_shared_learning() {
        with_world(|w| async move {
            let shared = teach(
                &w.storage,
                "run the unity tests before delivery",
                ScopeType::Project,
                None,
            );
            assert!(ids(&w.storage, ScopeFilterMode::ProjectOnly, None).contains(&shared));
        });
    }
}
