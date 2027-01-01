//! `src/config/preset-cli.test.ts`. Its third test asks `loadConfig`, which is not ported
//! here; `ported-tests.txt` says so.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use sb_config::preset_cli::{Console, run};
use sb_replay::TempDir;
use sb_values::cli::Widths;

fn preset_set(env_path: &str, name: &str) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let argv = ["set".to_owned(), name.to_owned()];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let code = runtime.block_on(run(
        &argv,
        env_path,
        Widths::default(),
        &mut Console::new(&mut out, &mut err),
    ));
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
}

#[test]
fn replaces_system_preset_and_keeps_every_other_line() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(
        &env_path,
        concat!(
            "# keys\nANTHROPIC_API_KEY=sk-",
            "test\nSYSTEM_PRESET=free\nOTHER=1\n"
        ),
    )
    .unwrap();

    preset_set(&env_path, "budget");

    let content = fs::read_to_string(&env_path).unwrap();
    assert!(content.contains("SYSTEM_PRESET=budget"));
    assert!(!content.contains("SYSTEM_PRESET=free"));
    assert!(content.contains(concat!("# keys\nANTHROPIC_API_KEY=sk-", "test\n")));
    assert!(content.contains("OTHER=1"));
    // Written via a temp file that is renamed into place: nothing left over.
    let others = fs::read_dir(dir.path())
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name() != ".env")
        .count();
    assert_eq!(others, 0);
}

#[cfg(unix)] // the assertion is the Unix mode bits
#[test]
fn leaves_the_env_readable_by_its_owner_only() {
    let dir = TempDir::new().unwrap();
    let env_path = dir.join(".env");
    fs::write(&env_path, concat!("ANTHROPIC_API_KEY=sk-", "test\n")).unwrap();
    fs::set_permissions(&env_path, fs::Permissions::from_mode(0o644)).unwrap();

    preset_set(&env_path, "balanced");

    let mode = fs::metadata(&env_path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(
        fs::read_to_string(&env_path)
            .unwrap()
            .contains("SYSTEM_PRESET=balanced")
    );
}
