//! The parts of `src/tests/integration/source-launcher.test.ts` that are about what the app is
//! told; `rust/fixtures/sb-app/ported-tests.txt` names them. The rest of that file is the
//! launcher's own work, which is not ported.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_log::runtime_paths::Env;

/// `STRADA_SOURCE_CHECKOUT` as the app is told it, given what it was set to.
fn told(args: &[&str], set: Option<&str>) -> Option<String> {
    let mut env = Env::new();
    if let Some(value) = set {
        env.insert("STRADA_SOURCE_CHECKOUT".to_owned(), value.to_owned());
    }
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    sb_app::launcher_env(&mut env, "/install", &args, "/cwd");
    env.get("STRADA_SOURCE_CHECKOUT").cloned()
}

#[test]
fn runs_repo_cli_commands_from_source() {
    let commands: [&[&str]; 9] = [
        &["cli"],
        &["start", "--channel", "cli"],
        &["doctor"],
        &["update"],
        &["version-info"],
        &["kill"],
        &["stop"],
        &["restart"],
        &["status"],
    ];
    for args in commands {
        assert_eq!(told(args, None).as_deref(), Some("true"), "{args:?}");
    }
}

#[test]
fn keeps_an_explicit_false_instead_of_forcing_true() {
    let flag = |set| told(&["cli"], set);
    assert_eq!(flag(Some("false")).as_deref(), Some("false"));
    assert_eq!(flag(Some("0")).as_deref(), Some("false"));
    // Running from source is still the answer for everyone else.
    assert_eq!(flag(None).as_deref(), Some("true"));
    assert_eq!(flag(Some("true")).as_deref(), Some("true"));
    assert_eq!(flag(Some("maybe")).as_deref(), Some("true"));
}
