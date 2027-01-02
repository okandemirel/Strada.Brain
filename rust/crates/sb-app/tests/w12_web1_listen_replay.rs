//! What `listen` of the setup wizard says where the failure is not a taken port
//! (`fixtures/sb-web/W12-WEB1/listen.ts`). One test only: it uses up the process's files.
#![allow(clippy::unwrap_used)]

#[path = "w10_set1_world/mod.rs"]
mod world;

use sb_js::json::{self, Value};

#[test]
fn listen_names_the_failure_as_the_original_does() {
    let recorded = json::parse(sb_replay::fixture_str!("sb-web/W12-WEB1/listen.json")).unwrap();
    let said = |key: &str| {
        let text = recorded.get(key).and_then(Value::as_str).unwrap();
        text.to_string_lossy()
    };
    let world = world::World::new();
    let listen = |port: u16| {
        let wizard = world.wizard(world.deps(), port);
        sb_rt::run(async move {
            let refused = wizard.listen().await.err().map(|e| e.to_string());
            if refused.is_none() {
                wizard.shutdown().await;
            }
            refused
        })
        .unwrap()
    };

    // The runtime is made while files can still be opened.
    let full = {
        let wizard = world.wizard(world.deps(), 3999);
        sb_rt::run(async move {
            let mut held = Vec::new();
            while let Ok(file) = std::fs::File::open("/dev/null") {
                held.push(file);
            }
            wizard.listen().await.err().map(|e| e.to_string())
        })
        .unwrap()
    };
    assert_eq!(full, Some(said("full")));

    // A user that may have the low port (root) is not refused: nothing to compare then.
    if let Some(low) = listen(81) {
        assert_eq!(low, said("low"));
    }
}
