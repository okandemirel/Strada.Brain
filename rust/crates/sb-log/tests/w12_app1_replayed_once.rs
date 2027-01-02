//! A variable that was set while the program ran and that a save of the setup then removed stays
//! removed at the next save: `process.env` holds no history.

use sb_log::runtime_paths::{self, Env};

#[test]
fn a_removed_variable_does_not_come_back_at_the_second_reload() {
    let mut env = Env::new();
    runtime_paths::set_env_var("W12_REPLAYED", "skill");
    runtime_paths::replay_env_changes(&mut env);
    assert_eq!(env.get("W12_REPLAYED").map(String::as_str), Some("skill"));
    // The save removed it.
    env.remove("W12_REPLAYED");
    runtime_paths::lay_env(&env, &["W12_REPLAYED".to_owned()]);

    runtime_paths::set_env_var("W12_OTHER", "1");
    runtime_paths::replay_env_changes(&mut env);
    runtime_paths::lay_env(&env, &[]);
    assert_eq!(env.get("W12_REPLAYED"), None);
    assert_eq!(runtime_paths::env_var("W12_REPLAYED"), None);
    assert_eq!(runtime_paths::env_var("W12_OTHER").as_deref(), Some("1"));
}
