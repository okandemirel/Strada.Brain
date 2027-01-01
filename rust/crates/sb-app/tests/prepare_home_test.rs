//! A `HOME` that only the `.env` names is `os.homedir()` once the file is loaded, so the
//! configuration folder is made below it.
// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use sb_log::runtime_paths::Env;
#[cfg(unix)]
use sb_replay::TempDir;

// On Windows `os.homedir()` reads `USERPROFILE`, which is always set, so no `.env` names it.
#[cfg(unix)]
#[test]
fn a_home_of_the_dotenv_holds_the_configuration() {
    let dir = TempDir::new().unwrap();
    let home = dir.join("home");
    std::fs::create_dir(dir.join(".git")).unwrap();
    std::fs::write(
        dir.join(".env"),
        format!("HOME={home}\nSTRADA_SOURCE_CHECKOUT=false\n"),
    )
    .unwrap();
    // `preset` is no command the launcher marks as a source checkout.
    let (paths, env) =
        sb_app::prepare_environment(Env::new(), &dir.path(), &["preset".to_owned()]).unwrap();
    assert_eq!(paths.config_root, format!("{home}/.strada"));
    assert_eq!(env.get("HOME"), Some(&home));
}
