//! `learning/storage/instinct-ownership.test.ts`, `legacy-owner-recovery.test.ts` and
//! `retrieval-age.test.ts`.

#![allow(clippy::unwrap_used)]

mod lrn3_pipeline_support;

use lrn3_pipeline_support::*;

const PROJECT: &str = "/projects/widget-shop";

/// `makeInstinct`: the original draws the id at random, here it is the name's.
fn make_instinct(name: &str, trigger: &str) -> Instinct {
    record(&format!(
        r#"{{"id":"instinct_{id}","name":"{name}","type":"correction","status":"active","confidence":0.8,"triggerPattern":"{trigger}","action":"do the thing","contextConditions":[]}}"#,
        id = name.replace(' ', "_"),
    ))
}

fn scope(env: &Env, id: &str, project: &str, kind: &str, user: Option<&str>) {
    env.storage
        .add_instinct_scope_v2(id, project, Some(kind), user)
        .unwrap();
}

fn scoped(
    env: &Env,
    project: &str,
    mode: &str,
    user: Option<&str>,
    age: Option<f64>,
) -> Vec<String> {
    let mut query = ScopeQuery::new(project, ScopeFilterMode::parse(mode).unwrap());
    query.user_id = user.map(str::to_owned);
    query.max_age_days = age;
    env.storage
        .get_instincts_for_scope(&query)
        .unwrap()
        .into_iter()
        .map(|i| i.id.as_str().to_owned())
        .collect()
}

fn ids_for(env: &Env, user: Option<&str>) -> Vec<String> {
    scoped(env, PROJECT, "all", user, None)
}

fn holds(ids: &[String], id: &str) -> bool {
    ids.iter().any(|held| held == id)
}

fn status(env: &Env, id: &str) -> String {
    env.get(id).status.as_str().to_owned()
}

const EVERYONE: [Option<&str>; 3] = [Some("alice"), Some("bob"), None];

/// Creates the rule and gives it its scope rows.
fn seeded(env: &Env, name: &str, trigger: &str, rows: &[(&str, &str, Option<&str>)]) -> String {
    let instinct = make_instinct(name, trigger);
    env.put(&instinct);
    let id = instinct.id.as_str().to_owned();
    for (project, kind, user) in rows {
        scope(env, &id, project, kind, *user);
    }
    id
}

fn sweep(env: &Env) -> (f64, f64) {
    let swept = env
        .storage
        .quarantine_ownerless_private_instincts()
        .unwrap();
    (swept.owner_recovered, swept.quarantined)
}

// ─── instinct ownership is decided per instinct ──────────────────────────────

#[test]
fn a_private_row_whose_owner_was_never_recorded_is_quarantined_not_broadcast() {
    run(|env| async move {
        let id = seeded(
            &env,
            "legacy user rule",
            "legacy trigger",
            &[(PROJECT, "user", None)],
        );
        sweep(&env);
        for user in EVERYONE {
            assert!(!holds(&ids_for(&env, user), &id), "reached {user:?}");
        }
        assert_eq!(status(&env, &id), "quarantined");
    });
}

#[test]
fn a_private_row_keeps_its_owner_when_the_owner_is_recoverable_from_another_scope_row() {
    run(|env| async move {
        let id = seeded(
            &env,
            "alice rule",
            "recoverable trigger",
            &[
                (PROJECT, "user", None),
                ("/projects/other", "user", Some("alice")),
            ],
        );
        assert_eq!(sweep(&env), (1.0, 0.0));
        assert_eq!(status(&env, &id), "active");
        assert!(holds(&ids_for(&env, Some("alice")), &id));
        assert!(!holds(&ids_for(&env, Some("bob")), &id));
        assert!(!holds(&ids_for(&env, None), &id));
    });
}

#[test]
fn an_ownerless_private_row_is_not_returned_even_before_the_quarantine_sweep_runs() {
    run(|env| async move {
        let id = seeded(
            &env,
            "legacy user rule",
            "legacy trigger two",
            &[(PROJECT, "user", None)],
        );
        for user in EVERYONE {
            assert!(!holds(&ids_for(&env, user), &id), "reached {user:?}");
        }
    });
}

#[test]
fn a_bookkeeping_session_hit_row_does_not_admit_another_owners_instinct() {
    run(|env| async move {
        let id = seeded(
            &env,
            "alice private",
            "alice private trigger",
            &[(PROJECT, "user", Some("alice"))],
        );
        env.storage
            .increment_cross_session_hit_count(&id, "session-xyz")
            .unwrap();
        assert!(!holds(&ids_for(&env, Some("bob")), &id));
        assert!(!holds(&ids_for(&env, None), &id));
        assert!(holds(&ids_for(&env, Some("alice")), &id));
    });
}

/// A project rule and a global rule, the first with `user` on its row.
fn shared_rules(env: &Env, user: Option<&str>) -> [String; 2] {
    [
        seeded(
            env,
            "project rule",
            "project trigger",
            &[(PROJECT, "project", user)],
        ),
        seeded(
            env,
            "global rule",
            "global trigger",
            &[("*", "global", None)],
        ),
    ]
}

fn reachable_by_everyone(env: &Env, rules: &[String; 2]) {
    for user in EVERYONE {
        let ids = scoped(env, PROJECT, "project+universal", user, None);
        for id in rules {
            assert!(holds(&ids, id), "{id} went dark for {user:?}");
        }
    }
}

#[test]
fn guard_project_and_global_learning_stays_reachable_for_every_caller() {
    run(|env| async move {
        let rules = shared_rules(&env, None);
        env.storage
            .increment_cross_session_hit_count(&rules[0], "session-1")
            .unwrap();
        sweep(&env);
        reachable_by_everyone(&env, &rules);
        for id in &rules {
            assert_eq!(status(&env, id), "active");
        }
    });
}

#[test]
fn guard_the_quarantine_sweep_leaves_an_owned_private_instinct_alone() {
    run(|env| async move {
        let id = seeded(
            &env,
            "owned private",
            "owned trigger",
            &[(PROJECT, "user", Some("alice"))],
        );
        env.storage
            .increment_cross_session_hit_count(&id, "session-2")
            .unwrap();
        assert_eq!(sweep(&env).1, 0.0);
        assert_eq!(status(&env, &id), "active");
        assert!(holds(&ids_for(&env, Some("alice")), &id));
    });
}

// ─── legacy ownership recovery ───────────────────────────────────────────────

#[test]
fn proof_two_private_owners_are_quarantined_as_ambiguous_not_adopted_by_one_of_them() {
    run(|env| async move {
        let id = seeded(
            &env,
            "disputed rule",
            "disputed trigger",
            &[
                (PROJECT, "user", None),
                ("/projects/a-alice", "user", Some("alice")),
                ("/projects/z-bob", "user", Some("bob")),
            ],
        );
        assert_eq!(sweep(&env), (0.0, 1.0));
        assert_eq!(status(&env, &id), "quarantined");
        for user in EVERYONE {
            assert!(!holds(&ids_for(&env, user), &id), "assigned to {user:?}");
        }
    });
}

#[test]
fn proof_reversed_insertion_and_project_path_order_the_answer_does_not_depend_on_row_order() {
    run(|env| async move {
        let id = seeded(
            &env,
            "disputed reversed",
            "disputed reversed trigger",
            &[
                ("/projects/a-bob", "user", Some("bob")),
                ("/projects/z-alice", "user", Some("alice")),
                (PROJECT, "user", None),
            ],
        );
        assert_eq!(sweep(&env).1, 1.0);
        for user in EVERYONE {
            assert!(!holds(&ids_for(&env, user), &id), "assigned to {user:?}");
        }
    });
}

#[test]
fn proof_a_project_row_carrying_a_user_id_does_not_establish_private_ownership() {
    run(|env| async move {
        let id = seeded(
            &env,
            "project row owner",
            "project row trigger",
            &[
                (PROJECT, "user", None),
                ("/projects/other", "project", Some("alice")),
            ],
        );
        assert_eq!(sweep(&env), (0.0, 1.0));
        assert!(!holds(&ids_for(&env, Some("alice")), &id));
    });
}

#[test]
fn an_ambiguously_owned_private_rule_reaches_nobody_even_before_the_sweep_runs() {
    run(|env| async move {
        let id = seeded(
            &env,
            "disputed unswept",
            "disputed unswept trigger",
            &[
                ("/projects/a-alice", "user", Some("alice")),
                ("/projects/z-bob", "user", Some("bob")),
            ],
        );
        for user in EVERYONE {
            assert!(!holds(&ids_for(&env, user), &id), "handed to {user:?}");
        }
    });
}

#[test]
fn a_bookkeeping_only_instinct_has_no_recoverable_owner_and_is_quarantined() {
    run(|env| async move {
        let id = seeded(
            &env,
            "bookkeeping only",
            "bookkeeping trigger",
            &[(PROJECT, "user", None)],
        );
        env.storage
            .increment_cross_session_hit_count(&id, "session-abc")
            .unwrap();
        assert_eq!(sweep(&env), (0.0, 1.0));
    });
}

#[test]
fn guard_a_single_recorded_owner_is_still_recovered_and_the_rule_keeps_working_for_her() {
    run(|env| async move {
        let id = seeded(
            &env,
            "alice rule",
            "recoverable trigger",
            &[
                (PROJECT, "user", None),
                ("/projects/other", "user", Some("alice")),
                ("/projects/third", "user", Some("alice")),
            ],
        );
        assert_eq!(sweep(&env), (1.0, 0.0));
        assert_eq!(status(&env, &id), "active");
        assert!(holds(&ids_for(&env, Some("alice")), &id));
        assert!(!holds(&ids_for(&env, Some("bob")), &id));
    });
}

#[test]
fn guard_shared_project_and_global_learning_is_untouched_by_the_sweep() {
    run(|env| async move {
        let rules = shared_rules(&env, Some("alice"));
        assert_eq!(sweep(&env), (0.0, 0.0));
        reachable_by_everyone(&env, &rules);
    });
}

// ─── retrieval age ───────────────────────────────────────────────────────────

const AGE_PROJECT: &str = "/projects/age";

fn aged(id: &str, created_days: f64, updated_days: f64, kind: &str) -> Instinct {
    let mut rule = record(&format!(
        r#"{{"id":"{id}","name":"{id}","type":"{kind}","status":"active","confidence":0.7,"triggerPattern":"error CS0246 when building {id}","action":"add the using directive for {id}","contextConditions":[]}}"#
    ));
    rule.created_at = date_now() - created_days * DAY;
    rule.updated_at = date_now() - updated_days * DAY;
    rule
}

fn retrievable(env: &Env) -> Vec<String> {
    scoped(env, AGE_PROJECT, "project+universal", None, Some(90.0))
}

#[test]
fn a_seed_convention_from_100_days_ago_is_still_retrievable() {
    run(|env| async move {
        let mut seed = aged("seed_old_convention", 100.0, 100.0, "seed");
        seed.seed = Some(true);
        env.put(&seed);
        scope(&env, "seed_old_convention", "*", "global", None);
        assert!(holds(&retrievable(&env), "seed_old_convention"));
    });
}

#[test]
fn a_rule_created_100_days_ago_and_used_yesterday_is_retrievable_one_untouched_for_100_days_is_not()
{
    run(|env| async move {
        for rule in [
            aged("rule_in_use", 100.0, 1.0, "error_fix"),
            aged("rule_forgotten", 100.0, 100.0, "error_fix"),
        ] {
            env.storage
                .create_instinct(&rule, Some(AGE_PROJECT))
                .unwrap();
        }
        let ids = retrievable(&env);
        assert!(holds(&ids, "rule_in_use"));
        assert!(!holds(&ids, "rule_forgotten"));
    });
}

#[test]
fn learning_an_aged_out_rule_again_brings_it_back_instead_of_being_refused_as_a_duplicate() {
    run(|env| async move {
        let pipeline = make(&env.storage, DEFAULT_LEARNING_CONFIG.clone());
        pipeline.set_project_path(AGE_PROJECT);
        let old = aged("rule_relearned", 100.0, 100.0, "error_fix");
        env.storage
            .create_instinct(&old, Some(AGE_PROJECT))
            .unwrap();
        assert!(!holds(&retrievable(&env), "rule_relearned"));

        let mut params = ConsiderInstinct::new(
            "error_fix".into(),
            old.trigger_pattern.clone(),
            old.action.clone(),
        );
        params.confidence = Some(0.5);
        let created = pipeline.consider_instinct_creation(params).await.unwrap();

        assert!(created.is_none());
        assert!(holds(&retrievable(&env), "rule_relearned"));
        pipeline.stop();
    });
}
