//! The lines the manager scenarios log, against the original's (`W9-CAM2/record-manager.ts`).

use std::path::PathBuf;

use sb_js::json::Value;
use sb_log::logger::capture::CapturedLine;
use sb_replay::TempDir;

use super::play;
use crate::re::{Rx, js_regex};

/// Set in the process that compares the log lines: a process has one logger, so they are
/// compared in one of their own.
pub(super) const LOG_RUN: &str = "SB_CAMPAIGN_MANAGER_LOGS";

pub(super) fn captured(lines: Vec<CapturedLine>) -> Value {
    Value::Array(
        lines
            .into_iter()
            .map(|line| {
                Value::Array(vec![
                    line.level.into(),
                    line.message.as_str().into(),
                    Value::Object(line.meta),
                ])
            })
            .collect(),
    )
}

/// The lines without what the two runs cannot share. The virtual clock starts on the day the
/// test runs, so the day of a masked time differs. And a `restart` step ends the recorder's
/// timers with the old manager, which this one cannot: the old manager's revival finds its
/// store closed and says so.
fn comparable(lines: &Value) -> String {
    let orphaned = |line: &Value| {
        sb_js::json::stringify(line)
            .unwrap()
            .contains(r#""Campaign self-revival failed",{"id":"#)
            && sb_js::json::stringify(line)
                .unwrap()
                .contains("The database connection is not open")
    };
    let kept = lines.as_array().unwrap().iter().filter(|l| !orphaned(l));
    let text = sb_js::json::stringify(&Value::Array(kept.cloned().collect())).unwrap();
    let units: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(&MASKED_DAY.sub(&units, "<day>T<clock>").unwrap())
}

js_regex!(MASKED_DAY, r"\d{4}-\d\d-\d\dT<clock>", "g");

#[test]
fn the_manager_logs_what_the_original_logs() {
    let Ok(log) = std::env::var(LOG_RUN) else {
        let dir = TempDir::new().unwrap();
        let name = "campaign::campaign_manager::tests_manager::w12_logs::the_manager_logs_what_the_original_logs";
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(LOG_RUN, format!("{}/manager.log", dir.path()))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(
            ran.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        return;
    };
    sb_log::logger::create_logger_with_console("info", &log, Box::new(std::io::sink())).unwrap();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W9-CAM2/manager.json");
    let mut differing = Vec::new();
    for case in sb_replay::load(&path).unwrap() {
        let recorded = case.input.get("logs").and_then(Value::as_array).unwrap();
        let steps = sb_rt::run(play(case.input.clone(), false)).unwrap();
        for (i, (step, recorded)) in steps.as_array().unwrap().iter().zip(recorded).enumerate() {
            let actual = comparable(step.get("logs").unwrap());
            let recorded = comparable(recorded);
            if actual != recorded {
                differing.push(format!(
                    "{} step {i}\n  ts   {recorded}\n  rust {actual}",
                    case.name
                ));
            }
        }
    }
    assert!(
        differing.is_empty(),
        "{} steps log differently:\n{}",
        differing.len(),
        differing[..differing.len().min(8)].join("\n")
    );
}
