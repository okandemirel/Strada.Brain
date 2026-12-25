//! `src/skills/skill-env-injector.test.ts`. The `process.env` of a case is a [`ProcessEnv`] of its
//! own.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::skill_env_injector::SkillEnvInjector;
use sb_js::json::{Object, Value};

fn setup() -> (Rc<ProcessEnv>, SkillEnvInjector) {
    let env = ProcessEnv::from_entries(Vec::new());
    let injector = SkillEnvInjector::new(env.clone());
    (env, injector)
}

fn inject(injector: &mut SkillEnvInjector, owner: &str, pairs: &[(&str, &str)]) {
    let env: Object = pairs.iter().map(|(k, v)| (*k, Value::from(*v))).collect();
    injector.inject(owner, &env).unwrap();
}

fn value(env: &ProcessEnv, key: &str) -> Option<String> {
    env.get(key)
}

fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

#[test]
fn sets_environment_variables_on_inject() {
    let (env, mut injector) = setup();
    inject(
        &mut injector,
        "test-skill",
        &[("SKILL_INJ_A", "alpha"), ("SKILL_INJ_B", "beta")],
    );
    assert_eq!(value(&env, "SKILL_INJ_A"), some("alpha"));
    assert_eq!(value(&env, "SKILL_INJ_B"), some("beta"));
}

#[test]
fn overwrites_existing_env_values() {
    let (env, mut injector) = setup();
    env.set("SKILL_INJ_EXISTING", "original");
    inject(
        &mut injector,
        "test-skill",
        &[("SKILL_INJ_EXISTING", "overwritten")],
    );
    assert_eq!(value(&env, "SKILL_INJ_EXISTING"), some("overwritten"));
}

#[test]
fn restores_previously_undefined_keys_by_deleting_them() {
    let (env, mut injector) = setup();
    inject(&mut injector, "test-skill", &[("SKILL_INJ_A", "injected")]);
    assert_eq!(value(&env, "SKILL_INJ_A"), some("injected"));
    injector.restore("test-skill");
    assert_eq!(value(&env, "SKILL_INJ_A"), None);
}

#[test]
fn restores_previously_set_keys_to_their_original_value() {
    let (env, mut injector) = setup();
    env.set("SKILL_INJ_EXISTING", "original");
    inject(
        &mut injector,
        "test-skill",
        &[("SKILL_INJ_EXISTING", "overwritten")],
    );
    assert_eq!(value(&env, "SKILL_INJ_EXISTING"), some("overwritten"));
    injector.restore("test-skill");
    assert_eq!(value(&env, "SKILL_INJ_EXISTING"), some("original"));
}

#[test]
fn is_a_no_op_when_restoring_a_skill_that_was_never_injected() {
    let (env, mut injector) = setup();
    injector.restore("nonexistent-skill");
    assert!(env.entries().is_empty());
}

#[test]
fn clears_the_snapshot_after_restore() {
    let (_env, mut injector) = setup();
    inject(&mut injector, "test-skill", &[("SKILL_INJ_A", "val")]);
    assert!(injector.has_snapshot("test-skill"));
    injector.restore("test-skill");
    assert!(!injector.has_snapshot("test-skill"));
}

#[test]
fn tracks_snapshots_independently_per_skill() {
    let (env, mut injector) = setup();
    inject(&mut injector, "skill-a", &[("SKILL_INJ_X", "from-a")]);
    inject(&mut injector, "skill-b", &[("SKILL_INJ_Y", "from-b")]);
    assert_eq!(value(&env, "SKILL_INJ_X"), some("from-a"));
    assert_eq!(value(&env, "SKILL_INJ_Y"), some("from-b"));

    injector.restore("skill-a");
    assert_eq!(value(&env, "SKILL_INJ_X"), None);
    assert_eq!(value(&env, "SKILL_INJ_Y"), some("from-b"));

    injector.restore("skill-b");
    assert_eq!(value(&env, "SKILL_INJ_Y"), None);
}

#[test]
fn a_then_b_on_the_same_key_remove_a_then_b() {
    let (env, mut injector) = setup();
    env.set("SKILL_INJ_X", "original");
    inject(&mut injector, "skill-a", &[("SKILL_INJ_X", "a")]);
    inject(&mut injector, "skill-b", &[("SKILL_INJ_X", "b")]);
    assert_eq!(value(&env, "SKILL_INJ_X"), some("b"));

    injector.restore("skill-a");
    assert_eq!(value(&env, "SKILL_INJ_X"), some("b"));
    assert!(!injector.has_snapshot("skill-a"));
    assert!(injector.has_snapshot("skill-b"));

    injector.restore("skill-b");
    assert_eq!(value(&env, "SKILL_INJ_X"), some("original"));
}

#[test]
fn a_then_b_remove_a_with_the_original_unset() {
    let (env, mut injector) = setup();
    inject(&mut injector, "skill-a", &[("SKILL_INJ_X", "a")]);
    inject(&mut injector, "skill-b", &[("SKILL_INJ_X", "b")]);
    injector.restore("skill-a");
    assert_eq!(value(&env, "SKILL_INJ_X"), some("b"));
    injector.restore("skill-b");
    assert_eq!(value(&env, "SKILL_INJ_X"), None);
}

#[test]
fn removing_the_top_owner_exposes_the_next_overlay_not_the_original() {
    let (env, mut injector) = setup();
    env.set("SKILL_INJ_X", "original");
    inject(&mut injector, "skill-a", &[("SKILL_INJ_X", "a")]);
    inject(&mut injector, "skill-b", &[("SKILL_INJ_X", "b")]);
    inject(&mut injector, "skill-c", &[("SKILL_INJ_X", "c")]);
    injector.restore("skill-c");
    assert_eq!(value(&env, "SKILL_INJ_X"), some("b"));
    injector.restore("skill-b");
    assert_eq!(value(&env, "SKILL_INJ_X"), some("a"));
    injector.restore("skill-a");
    assert_eq!(value(&env, "SKILL_INJ_X"), some("original"));
}

#[test]
fn re_injecting_the_same_owner_replaces_its_overlay() {
    let (env, mut injector) = setup();
    inject(&mut injector, "skill-a", &[("SKILL_INJ_X", "a1")]);
    inject(
        &mut injector,
        "skill-a",
        &[("SKILL_INJ_X", "a2"), ("SKILL_INJ_Y", "y")],
    );
    assert_eq!(value(&env, "SKILL_INJ_X"), some("a2"));
    injector.restore("skill-a");
    assert_eq!(value(&env, "SKILL_INJ_X"), None);
    assert_eq!(value(&env, "SKILL_INJ_Y"), None);
}
