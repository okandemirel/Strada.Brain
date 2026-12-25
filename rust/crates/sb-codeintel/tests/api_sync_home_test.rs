//! The case of `intelligence/strada-api-sync.test.ts` that takes `HOME` away. One test: it
//! changes the environment of the process.

#![allow(clippy::unwrap_used)]

use sb_codeintel::intelligence::strada_api_sync::strada_git_cache_root;
use sb_log::runtime_paths::{
    Platform, home_dir, process_env, resolve_launch_cwd, resolve_strada_home,
};

/// `join(resolveStradaHome(), "framework-cache")`.
fn expected() -> String {
    let env = process_env();
    let home = home_dir();
    let cwd = resolve_launch_cwd(&env, &home);
    let app_home = resolve_strada_home(&env, &home, &cwd, Platform::current());
    sb_js::path::join(&[&app_home, "framework-cache"])
}

#[test]
fn lives_in_the_app_home_not_a_home_or_tmp_guess() {
    let saved = std::env::var_os("HOME");
    // SAFETY: the one test of the binary; no other thread reads the environment.
    #[allow(unsafe_code, clippy::disallowed_methods)]
    unsafe {
        std::env::remove_var("HOME");
    }
    assert_eq!(strada_git_cache_root(), expected());
    if let Some(saved) = saved {
        // SAFETY: as above.
        #[allow(unsafe_code, clippy::disallowed_methods)]
        unsafe {
            std::env::set_var("HOME", saved);
        }
    }
    assert_eq!(strada_git_cache_root(), expected());
}
