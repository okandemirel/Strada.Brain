//! The original's `loadConfig()` with no override, for a program that hands its environment
//! over as a map: what it reads is kept, and `getCachedConfig()` gives it (W12-BACK1).

use sb_config::config::config::{
    get_cached_config, load_config, load_process_config, reset_config_cache,
};
use sb_log::runtime_paths::Env;

fn env(project: &str, db: &str) -> Env {
    [
        ("ANTHROPIC_API_KEY", "x".to_owned()),
        ("UNITY_PROJECT_PATH", project.to_owned()),
        ("MEMORY_DB_PATH", db.to_owned()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

#[test]
fn the_process_configuration_is_kept_and_an_override_is_not() {
    let dir = std::env::temp_dir();
    let project = dir.to_str().unwrap();
    let first = env(project, &format!("{project}/first"));
    let second = env(project, &format!("{project}/second"));
    reset_config_cache();

    load_config(Some(&first)).unwrap();
    assert!(get_cached_config().is_none());

    let kept = load_process_config(&first).unwrap();
    assert_eq!(
        get_cached_config().unwrap().memory.db_path,
        kept.memory.db_path
    );
    assert_eq!(
        load_process_config(&second).unwrap().memory.db_path,
        kept.memory.db_path
    );

    reset_config_cache();
    assert_ne!(
        load_process_config(&second).unwrap().memory.db_path,
        kept.memory.db_path
    );
}
