//! What the bundled skills ship with, and the environment their programs see.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::Path;

#[cfg(unix)]
use sb_extensions::env::{EnvHost, ProcessEnv};
#[cfg(unix)]
use sb_extensions::skills::bundled::github_utils::exec_on;
#[cfg(unix)]
use sb_replay::TempDir;

#[test]
fn ships_every_skill_md_unchanged() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    for name in [
        "file-utils",
        "github-utils",
        "hello-world",
        "json-utils",
        "system-info",
        "unity-helpers",
        "web-search",
    ] {
        let shipped = std::fs::read(manifest.join(format!("bundled/{name}/SKILL.md"))).unwrap();
        let original = manifest.join(format!("../../../src/skills/bundled/{name}/SKILL.md"));
        assert_eq!(shipped, std::fs::read(original).unwrap(), "{name}");
    }
}

#[cfg(unix)] // runs a /bin/sh script.
/// `gh` and `df` see `process.env`, not what the operating system gave this process.
#[test]
fn a_bundled_program_sees_the_process_environment_only() {
    sb_rt::run(async {
        let dir = TempDir::new().unwrap();
        let bin = dir.path().to_owned();
        let fake = format!("{bin}/fake");
        std::fs::write(
            &fake,
            "#!/bin/sh\nprintf '%s|%s' \"$SB_MARK\" \"${CARGO_MANIFEST_DIR-unset}\"\n",
        )
        .unwrap();
        sb_log::node_fs::set_mode(&fake, 0o755).unwrap();
        let env = ProcessEnv::from_entries(vec![
            ("PATH".into(), bin),
            ("SB_MARK".into(), "from process.env".into()),
        ]);
        let exec = exec_on(EnvHost::system(env));
        let result = exec("fake", &[], 10_000.0, None).await.unwrap();
        assert_eq!(result.stdout.to_string_lossy(), "from process.env|unset");
    })
    .unwrap();
}
