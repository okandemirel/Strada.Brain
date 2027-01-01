//! W10-CMP3: the rest of the shadow comparison of both daemons, over the comparison of
//! W10-CMP1. Each script's original is recorded (`fixtures/sb-app/W10-CMP3`); a run lays the
//! port beside the recording. `SB_CMP3_LIVE=1` runs the original too. Scripts named as
//! arguments run alone. Needs `node` and the repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[cfg(unix)]
#[path = "w10_cmp3/anchor.rs"]
mod anchor;
#[cfg(unix)]
#[path = "w10_cmp1/expected.rs"]
// Shared with W10-CMP1's test: each binary uses a part.
#[allow(dead_code)]
mod expected;
#[cfg(unix)]
#[path = "w10_cmp1/normal.rs"]
mod normal;
#[cfg(unix)]
#[path = "w10_cmp3/run.rs"]
mod run;
#[cfg(unix)]
#[path = "w10_cmp1/script.rs"]
// Shared with W10-CMP1's test: each binary uses a part.
#[allow(dead_code)]
mod script;
#[cfg(unix)]
#[path = "w10_cmp1/world.rs"]
// Shared with W10-CMP1's test: each binary uses a part.
#[allow(dead_code)]
mod world;

#[cfg(unix)]
#[path = "w10_cmp3/inflight.rs"]
mod inflight;
#[cfg(unix)]
#[path = "w10_cmp3/slack.rs"]
mod slack;
#[cfg(unix)]
#[path = "w10_cmp3/small_project.rs"]
mod small_project;
#[cfg(unix)]
#[path = "w10_cmp3/telegram.rs"]
mod telegram;

#[cfg(unix)]
#[path = "w10_cmp3/campaign.rs"]
mod campaign;
#[cfg(unix)]
#[path = "w10_cmp3/chat.rs"]
mod chat;
#[cfg(unix)]
#[path = "w10_cmp3/discord.rs"]
mod discord;
#[cfg(unix)]
#[path = "w10_cmp3/goal.rs"]
mod goal;
#[cfg(unix)]
#[path = "w10_cmp3/heartbeat.rs"]
mod heartbeat;

#[cfg(unix)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::env::var_os(world::DAEMON).is_some() {
        let install = std::env::var("STRADA_INSTALL_ROOT").expect("an install root");
        let code = sb_app::index::run(&install, &args, Default::default());
        std::process::exit(i32::from(code));
    }
    let scripts: &[(&str, fn())] = &[
        ("campaign", campaign::script),
        ("goal", goal::script),
        ("heartbeat", heartbeat::script),
        ("small-project", small_project::script),
        ("telegram", telegram::script),
        ("discord", discord::script),
        ("slack", slack::script),
        ("inflight", inflight::script),
    ];
    // Options of the test runner (`--nocapture`) name no script.
    let named: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    for (name, script) in scripts {
        if named.is_empty() || named.iter().any(|a| a.as_str() == *name) {
            script();
        }
    }
}

#[cfg(not(unix))]
fn main() {}
